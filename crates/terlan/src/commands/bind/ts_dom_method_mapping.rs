use super::*;

/// Maps one TypeScript method into a DOM method plan.
///
/// Inputs:
/// - `interface_name`: source interface name for diagnostics.
/// - `method`: neutral method declaration.
/// - `allow_partial`: allow omitting an optional suffix in declaration bindings.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `Some(DomMethodPlan)` when the method or its callable prefix maps.
/// - `None` when a required type mapping is skipped with diagnostics.
///
/// Transformation:
/// - Converts method signature types and derives Terlan names without changing
///   the underlying JavaScript method name.
pub(in crate::commands::bind) fn map_method(
    interface_name: &str,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    allow_partial: bool,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomMethodPlan> {
    map_method_with_bounds(
        interface_name,
        this_type,
        method,
        allow_partial,
        None,
        skipped,
    )
}

pub(in crate::commands::bind) fn map_method_with_bounds(
    interface_name: &str,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    allow_partial: bool,
    declarations: Option<&BTreeMap<String, &TsDeclaration>>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomMethodPlan> {
    map_method_contract(
        interface_name,
        this_type,
        method,
        allow_partial,
        declarations,
        None,
        skipped,
    )
}

pub(in crate::commands::bind) fn map_method_contract(
    interface_name: &str,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    allow_partial: bool,
    declarations: Option<&BTreeMap<String, &TsDeclaration>>,
    projected_return: Option<String>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomMethodPlan> {
    let projected = variadic_calls::project_open_arguments(method, this_type);
    let method = projected.as_ref().unwrap_or(method);
    let anchors: BTreeSet<_> = method
        .params
        .iter()
        .filter(|param| !param.optional && !param.rest)
        .filter_map(|param| match &param.ty {
            TsTypeRef::Named(name) if method.type_params.contains(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let mut params = Vec::new();
    for (index, param) in method.params.iter().enumerate() {
        let source = format!("{interface_name}.{} parameter {}", method.name, param.name);
        let rest = if param.rest && matches!(&param.ty, TsTypeRef::ReadonlyArray(_)) {
            declarations
                .and_then(|declarations| {
                    raw_host_value(&param.ty, declarations, &method.type_params)
                })
                .map(|ty| TsParameterDeclaration {
                    ty,
                    ..param.clone()
                })
        } else {
            None
        };
        let param = rest.as_ref().unwrap_or(param);
        let deferred = (allow_partial && !param.optional && !param.rest)
            .then(|| {
                let mut projected = param.clone();
                let mut found = false;
                let valid =
                    defer_inference(&mut projected.ty, &method.type_params, &anchors, &mut found);
                (valid && found).then_some(projected)
            })
            .flatten();
        let mapped = map_param(
            source,
            this_type,
            deferred.as_ref().unwrap_or(param),
            matches!(
                method.call_kind,
                TsCallKind::Call
                    | TsCallKind::GuardedCall
                    | TsCallKind::UnionCall
                    | TsCallKind::NonconstructibleCall
                    | TsCallKind::ClassConstruct
                    | TsCallKind::Construct
                    | TsCallKind::ModuleFunction
            ),
            skipped,
        );
        match mapped {
            Some(mut mapped) => {
                mapped.skip_inference = deferred.is_some();
                params.push(mapped);
            }
            None if allow_partial && method.params[index..].iter().all(|param| param.optional) => {
                break;
            }
            None => return None,
        }
    }

    let return_type = crate::commands::bind::ts_parser_adapter::specialize_this_type(
        &method.return_type,
        this_type,
    );
    let narrows_parameter = matches!(method.call_kind, TsCallKind::Predicate { .. });
    let return_type = if let Some(projected) = projected_return {
        projected
    } else {
        mapped_type_or_skip(
            format!("{interface_name}.{} return", method.name),
            map_ts_result_to_terlan(&return_type),
            skipped,
        )?
    };
    let return_type = if narrows_parameter {
        format!("Option[{return_type}]")
    } else if matches!(
        method.call_kind,
        TsCallKind::GuardedCall | TsCallKind::NonconstructibleCall | TsCallKind::ClassConstruct
    ) {
        format!("std.core.Option[{return_type}]")
    } else {
        return_type
    };

    let mut type_constraints = Vec::new();
    let mut record_bounds = Vec::new();
    let mut property_key_bounds = Vec::new();
    let mut object_bounds = Vec::new();
    let mut raw_value_bounds = Vec::new();
    let independent_result = !method.type_params.iter().any(|parameter| {
        crate::commands::bind::ts_parser_adapter::mentions_type_parameter(
            &method.return_type,
            parameter,
        )
    });
    for (name, constraint) in method.type_params.iter().zip(&method.type_constraints) {
        let ty = if let Some(constraint) = constraint {
            if *constraint == TsTypeRef::ObjectBound {
                object_bounds.push(name.clone());
                type_constraints.push(None);
                continue;
            }
            if matches!(constraint, TsTypeRef::Generic { name, args }
                if name == "std.js.Record" && matches!(args.as_slice(), [TsTypeRef::Named(value)] if value == "std.js.Unknown"))
            {
                record_bounds.push(name.clone());
                type_constraints.push(None);
                continue;
            }
            if matches!(constraint, TsTypeRef::KeyedRecord { keys, value }
                if keys.index_key_domains().is_some_and(|domains| domains.len() == 3)
                    && (value.as_ref() == &TsTypeRef::Unknown
                        || matches!(value.as_ref(), TsTypeRef::Named(name) if name == "std.js.Unknown")))
            {
                property_key_bounds.push(name.clone());
                raw_value_bounds.push(name.clone());
                type_constraints.push(None);
                continue;
            }
            let named_bound = declarations.is_some_and(|declarations| {
                supports_named_method_bound(constraint, declarations, independent_result)
            }) || matches!(constraint, TsTypeRef::Generic { name, .. }
                    if name == crate::support::js_binding_registry::TYPESCRIPT_ARGUMENT);
            if !matches!(constraint, TsTypeRef::Record(_)) && !named_bound {
                skipped.push(DomSkippedDeclaration {
                    source: format!("{interface_name}.{}", method.name),
                    reason: "ts_bindgen.unsupported_generic_constraint",
                    detail: if constraint.is_key_constraint() {
                        "the general key-dependent signature requires indexed return types".into()
                    } else {
                        "generic method constraints must not be erased".into()
                    },
                });
                return None;
            }
            let ty = crate::commands::bind::ts_parser_adapter::specialize_this_type(
                constraint, this_type,
            );
            Some(mapped_type_or_skip(
                format!("{interface_name}.{} constraint {name}", method.name),
                map_ts_type_to_terlan(&ty),
                skipped,
            )?)
        } else {
            None
        };
        type_constraints.push(ty);
    }

    Some(DomMethodPlan {
        explicit_receiver: None,
        partial: method.partial
            || !raw_value_bounds.is_empty()
            || params.len() != method.params.len()
            || (method.fixed_key.is_some() && method.call_kind != TsCallKind::Call),
        fixed_key: method.fixed_key.clone(),
        fixed_key_prefix: method.fixed_key_prefix.clone(),
        index_template: None,
        call_kind: method.call_kind,
        type_params: method.type_params.clone(),
        type_constraints,
        callable_bounds: Vec::new(),
        record_bounds,
        property_key_bounds,
        object_bounds,
        field_projections: Vec::new(),
        string_key_bounds: Vec::new(),
        raw_value_bounds,
        omittable_record: None,
        payload_bound: None,
        application: None,
        record_guard: None,
        string_templates: None,
        js_name: method.name.clone(),
        terlan_name: match method.call_kind {
            TsCallKind::Call
            | TsCallKind::GuardedCall
            | TsCallKind::UnionCall
            | TsCallKind::NonconstructibleCall => "call".into(),
            TsCallKind::Construct | TsCallKind::ClassConstruct => "new".into(),
            TsCallKind::Index { .. } | TsCallKind::IndexSet => {
                let domain = method.name.trim_start_matches('[').trim_end_matches(']');
                let prefix = if method.call_kind == TsCallKind::IndexSet {
                    "set"
                } else {
                    "get"
                };
                format!("{prefix}_{domain}_index")
            }
            TsCallKind::Method
            | TsCallKind::ModuleFunction
            | TsCallKind::ModuleValue
            | TsCallKind::Predicate { .. } => match &method.fixed_key {
                Some(key) => {
                    let prefix = method.fixed_key_prefix.iter().fold(
                        method.name.clone(),
                        |name, literal| {
                            let label = literal
                                .split('/')
                                .rfind(|part| !part.is_empty())
                                .unwrap_or(literal);
                            format!("{name}_{label}")
                        },
                    );
                    source_name_to_terlan_identifier(&format!("{prefix}_{key}"))
                }
                None => source_name_to_terlan_identifier(&method.name),
            },
            TsCallKind::TuplePack
            | TsCallKind::RecordEntries
            | TsCallKind::Identity
            | TsCallKind::ReceiverFactory { .. }
            | TsCallKind::RecordNarrow
            | TsCallKind::RecordKeyNarrow
            | TsCallKind::StringNarrow
            | TsCallKind::PrimitiveNarrow
            | TsCallKind::ArrayNarrow
            | TsCallKind::ReceiverCall { .. } => {
                unreachable!("synthetic method is mapped separately")
            }
        },
        doc: method.doc.clone(),
        optional: method.optional,
        params,
        return_type,
        undefined_only: undefined_only(&method.return_type, false),
    })
}

// Follow aliases to host interfaces or named dictionaries. Direct dictionary
// bounds can use the existing string-key or method application plans.
pub(in crate::commands::bind) fn supports_named_method_bound<'a>(
    mut bound: &'a TsTypeRef,
    declarations: &BTreeMap<String, &'a TsDeclaration>,
    independent_result: bool,
) -> bool {
    let mut visited = BTreeSet::new();
    loop {
        let (TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. }) = bound else {
            return false;
        };
        if name.starts_with("std.js.Dom.") || (name == "std.js.Record" && !visited.is_empty()) {
            return true;
        }
        if !visited.insert(name) {
            return false;
        }
        match declarations.get(name) {
            Some(declaration @ TsDeclaration::Interface(interface)) => {
                return (!interface.plain_record
                    && !interface.structural_record
                    && interface.alias.is_none())
                    || (independent_result
                        && interface.parents.is_empty()
                        && interface.alias.is_none()
                        && record_shapes::closed_record(declaration).is_some());
            }
            Some(declaration @ TsDeclaration::TypeAlias(alias)) => {
                if independent_result && record_shapes::closed_record(declaration).is_some() {
                    return true;
                }
                bound = &alias.ty;
            }
            _ => return false,
        }
    }
}

/// A whole argument can be checked after inference when its method type
/// parameters are all wrapped in NoInfer and have required input sources.
pub(in crate::commands::bind) fn defer_inference(
    ty: &mut TsTypeRef,
    type_params: &[String],
    anchors: &BTreeSet<&str>,
    found: &mut bool,
) -> bool {
    if let TsTypeRef::NoInfer(operand) = ty {
        if !matches!(operand.as_ref(), TsTypeRef::Named(name) if anchors.contains(name.as_str())) {
            return false;
        }
        *found = true;
        *ty = operand.as_ref().clone();
        return true;
    }
    if matches!(ty, TsTypeRef::Named(name) if type_params.contains(name)) {
        return false;
    }
    let mut valid = true;
    ty.for_each_child_mut(|child| valid &= defer_inference(child, type_params, anchors, found));
    valid
}

pub(in crate::commands::bind) fn map_index_members(
    interface_name: &str,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Vec<DomMemberPlan> {
    let TsCallKind::Index { readonly } = method.call_kind else {
        return Vec::new();
    };
    let Some(domains) = index_domains(&method.params[0].ty) else {
        skipped.push(DomSkippedDeclaration {
            source: format!("{interface_name}.{}", method.name),
            reason: "ts_bindgen.unsupported_index_key",
            detail:
                "index bindings require a string, number, symbol, or single-string template key"
                    .into(),
        });
        return Vec::new();
    };
    let value_type = index_value_type(&method.return_type);
    let mut result = Vec::new();
    for (name, key, template) in domains {
        let mut operation = method.clone();
        operation.name = name;
        operation.params[0].ty = key;
        if template.is_some() {
            operation.params[0].name = "key_fragment".into();
        }
        operation.return_type = index_read_type(&value_type);
        if let Some(mut reader) = map_method(interface_name, this_type, &operation, false, skipped)
        {
            apply_index_template(&mut reader, "get", &template);
            result.push(DomMemberPlan::Method(Box::new(reader)));
        }
        if readonly {
            continue;
        }
        operation.call_kind = TsCallKind::IndexSet;
        operation.params.push(TsParameterDeclaration {
            name: "value".into(),
            ty: value_type.clone(),
            optional: false,
            rest: false,
        });
        operation.return_type = TsTypeRef::Primitive(TsPrimitiveType::Void);
        if let Some(mut writer) = map_method(interface_name, this_type, &operation, false, skipped)
        {
            apply_index_template(&mut writer, "set", &template);
            result.push(DomMemberPlan::Method(Box::new(writer)));
        }
    }
    result
}

pub(in crate::commands::bind) type IndexDomain = (String, TsTypeRef, Option<[String; 2]>);

pub(in crate::commands::bind) fn index_domains(key: &TsTypeRef) -> Option<Vec<IndexDomain>> {
    if let Some(domains) = key.index_key_domains() {
        return Some(
            domains
                .into_iter()
                .map(|(domain, key)| (format!("[{domain}]"), key.clone(), None))
                .collect(),
        );
    }
    if let TsTypeRef::Union(arms) = key {
        let mut domains = BTreeMap::new();
        for arm in arms {
            for domain in index_domains(arm)? {
                domains.insert(domain.0.clone(), domain);
            }
        }
        return Some(domains.into_values().collect());
    }
    let (prefix, suffix) = key.index_template()?;
    Some(vec![(
        template_index_name(prefix, suffix),
        TsTypeRef::Primitive(TsPrimitiveType::String),
        Some([prefix.into(), suffix.into()]),
    )])
}

pub(in crate::commands::bind) fn apply_index_template(
    method: &mut DomMethodPlan,
    verb: &str,
    template: &Option<[String; 2]>,
) {
    let Some([prefix, suffix]) = template else {
        return;
    };
    let identifier = |value: &str| {
        let name = source_name_to_terlan_identifier(value);
        let name = name.trim_matches('_');
        if name.is_empty() {
            "key".into()
        } else {
            name.to_owned()
        }
    };
    method.terlan_name = match (prefix.is_empty(), suffix.is_empty()) {
        (_, true) => format!("{verb}_{}_index", identifier(prefix)),
        (true, false) => format!("{verb}_index_ending_{}", identifier(suffix)),
        (false, false) => format!(
            "{verb}_{}_index_ending_{}",
            identifier(prefix),
            identifier(suffix)
        ),
    };
    method.index_template.clone_from(template);
}

pub(in crate::commands::bind) fn index_value_type(value: &TsTypeRef) -> TsTypeRef {
    match value {
        TsTypeRef::Primitive(TsPrimitiveType::Void) => TsTypeRef::Named("std.js.Undefined".into()),
        TsTypeRef::Union(arms) => TsTypeRef::Union(arms.iter().map(index_value_type).collect()),
        other => other.clone(),
    }
}

pub(in crate::commands::bind) fn index_read_type(value: &TsTypeRef) -> TsTypeRef {
    if matches!(
        value,
        TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. }
    ) {
        return TsTypeRef::Generic {
            name: "std.js.Callable.UndefinedOr".into(),
            args: vec![value.clone()],
        };
    }
    let missing = TsTypeRef::Named("std.js.Undefined".into());
    if value == &missing || matches!(value, TsTypeRef::Named(name) if name == "std.js.Unknown") {
        return value.clone();
    }
    let mut arms = match value {
        TsTypeRef::Union(arms) => arms.clone(),
        value => vec![value.clone()],
    };
    if !arms.contains(&missing) {
        arms.push(missing);
    }
    TsTypeRef::Union(arms)
}

/// Keeps the call open over input and result types whose exact application
/// can be proved by the declaration evaluator.
pub(in crate::commands::bind) fn application_method(
    interface: &TsInterfaceDeclaration,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    opaque_types: &BTreeSet<String>,
) -> Option<DomMethodPlan> {
    let (input, argument) = method.application_input()?;
    if !has_opaque_generic_result(method, opaque_types)
        || interface.type_params.contains(input)
        || interface.members.iter().filter(|member| {
            matches!(member, TsInterfaceMember::Method(candidate) if candidate.name == method.name
                && (argument == MethodApplicationArgument::Value
                    || (!candidate.type_params.is_empty() && candidate.type_defaults[1..].iter().all(Option::is_some))))
                || matches!(member, TsInterfaceMember::Unsupported(candidate) if candidate.source == method.name)
        }).count() != 1
    {
        return None;
    }
    let namespace = binding_namespace(&interface.namespace);
    let operation = format!(
        "{namespace}.{}.{}",
        terlan_type_name(&interface.name),
        method.name
    );
    let mut shape = method.clone();
    shape.type_constraints.fill(None);
    if argument == MethodApplicationArgument::Value {
        let mut output = "BindingOutput".to_string();
        while &output == input || interface.type_params.contains(&output) {
            output.push('_');
        }
        shape.type_params.push(output.clone());
        shape.type_constraints.push(None);
        shape.params[0].ty = TsTypeRef::Named(input.clone());
        shape.return_type = TsTypeRef::Named(output);
    }
    let mut plan = map_method(&interface.name, this_type, &shape, false, &mut Vec::new())?;
    plan.partial = true;
    plan.application = Some(MethodApplicationPlan::Open {
        operation,
        argument,
    });
    Some(plan)
}

pub(in crate::commands::bind) fn has_opaque_generic_result(
    method: &TsMethodDeclaration,
    opaque_types: &BTreeSet<String>,
) -> bool {
    matches!(&method.return_type, TsTypeRef::Generic { name, .. } if opaque_types.contains(name))
}

/// An optional generic value can itself be null; only its declared absence is None.
pub(in crate::commands::bind) fn undefined_only(ty: &TsTypeRef, optional: bool) -> bool {
    fn contains(ty: &TsTypeRef, null: bool) -> bool {
        match ty {
            TsTypeRef::Null => null,
            TsTypeRef::Undefined => !null,
            TsTypeRef::Union(types) => types.iter().any(|ty| contains(ty, null)),
            _ => false,
        }
    }
    (optional || contains(ty, false)) && !contains(ty, true)
}

/// Maps one TypeScript method parameter into a DOM parameter plan.
///
/// Inputs:
/// - `interface_name`: source interface name for diagnostics.
/// - `method_name`: source method name for diagnostics.
/// - `param`: neutral parameter declaration.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `Some(DomParamPlan)` when the parameter type maps successfully.
/// - `None` when mapping is skipped with diagnostics.
///
/// Transformation:
/// - Converts the parameter type and normalizes the generated Terlan parameter
///   name.
pub(in crate::commands::bind) fn map_param(
    source: String,
    this_type: &TsTypeRef,
    param: &TsParameterDeclaration,
    callable: bool,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomParamPlan> {
    let mut ty =
        crate::commands::bind::ts_parser_adapter::specialize_this_type(&param.ty, this_type);
    if callable
        && !param.optional
        && (ty == TsTypeRef::Undefined
            || matches!(&ty, TsTypeRef::Union(arms) if arms.contains(&TsTypeRef::Undefined)))
    {
        // A required JavaScript undefined is a value and occupies its slot.
        ty = record_variants::raw_nullish(&ty);
    }
    let terlan_type = mapped_type_or_skip(source, map_ts_type_to_terlan(&ty), skipped)?;
    let optional_alternatives = match &ty {
        TsTypeRef::Union(arms)
            if callable
                && param.optional
                && arms.iter().all(|arm| {
                    !matches!(
                        arm,
                        TsTypeRef::Null | TsTypeRef::Undefined | TsTypeRef::Never
                    )
                }) =>
        {
            arms.iter()
                .filter_map(|arm| {
                    map_ts_type_to_terlan(&TsTypeRef::Union(vec![arm.clone()])).terlan_type
                })
                .collect()
        }
        _ => Vec::new(),
    };

    Some(DomParamPlan {
        js_name: param.name.clone(),
        terlan_name: source_name_to_terlan_identifier(&param.name),
        optional: param.optional,
        rest: param.rest,
        skip_inference: false,
        terlan_type,
        optional_alternatives,
    })
}

/// Extracts a mapped Terlan type or records skip diagnostics.
///
/// Inputs:
/// - `source`: source declaration path for diagnostics.
/// - `mapping`: T0.3 type mapping result.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `Some(String)` when a Terlan type was produced.
/// - `None` when one or more skip diagnostics were recorded.
///
/// Transformation:
/// - Converts type-level skip diagnostics into DOM declaration skip entries.
pub(in crate::commands::bind) fn mapped_type_or_skip(
    source: String,
    mapping: TsTypeMapping,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<String> {
    if let Some(terlan_type) = mapping.terlan_type {
        return Some(terlan_type);
    }

    for skip in mapping.skipped {
        skipped.push(skip_to_dom_skipped(source.clone(), skip));
    }
    None
}

/// Converts a type skip diagnostic into a DOM skip diagnostic.
///
/// Inputs:
/// - `source`: declaration path where the skip occurred.
/// - `skip`: type-level skip diagnostic.
///
/// Output:
/// - DOM-level skip diagnostic.
///
/// Transformation:
/// - Preserves the stable reason code and carries the source type label into
///   generated-manifest-ready detail text.
pub(in crate::commands::bind) fn skip_to_dom_skipped(
    source: String,
    skip: TsTypeSkip,
) -> DomSkippedDeclaration {
    DomSkippedDeclaration {
        source,
        reason: skip.reason,
        detail: skip.source,
    }
}

// Read access may safely widen literal types; writes must preserve the full
// declaration contract. Opaque generic payloads retain their original type.
pub(in crate::commands::bind) fn writable_type(ty: &TsTypeRef, type_params: &[String]) -> bool {
    match ty {
        TsTypeRef::Primitive(
            TsPrimitiveType::String | TsPrimitiveType::Number | TsPrimitiveType::Boolean,
        ) => true,
        TsTypeRef::Named(name) => type_params.contains(name),
        TsTypeRef::Array(inner) => writable_type(inner, type_params),
        TsTypeRef::Union(types) => types.iter().all(|ty| {
            matches!(ty, TsTypeRef::Null | TsTypeRef::Undefined) || writable_type(ty, type_params)
        }),
        _ => false,
    }
}

pub(in crate::commands::bind) fn typed_opaque_field(
    ty: &TsTypeRef,
    opaque_types: &BTreeSet<String>,
) -> bool {
    match ty {
        TsTypeRef::Named(name) => opaque_types.contains(name),
        TsTypeRef::Generic { name, args } if name == "std.js.Record" => {
            matches!(args.as_slice(), [TsTypeRef::Named(value)] if opaque_types.contains(value))
        }
        _ => false,
    }
}

pub(in crate::commands::bind) fn raw_readonly_array(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> bool {
    matches!(ty, TsTypeRef::Generic { name, .. } if name == "std.js.ReadonlyArray")
        && record_variants::recursive_unions::is_raw_value(ty, declarations)
}

pub(in crate::commands::bind) fn raw_union_field(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> bool {
    let resolved = match ty {
        TsTypeRef::Named(name) => match declarations.get(name) {
            Some(TsDeclaration::TypeAlias(alias)) if alias.type_params.is_empty() => &alias.ty,
            _ => return false,
        },
        value => value,
    };
    matches!(resolved, TsTypeRef::Union(arms) if arms.len() > 1)
        && record_variants::recursive_unions::is_raw_value(ty, declarations)
}
