use super::*;

/// Maps one TypeScript interface into a DOM module plan.
///
/// Inputs:
/// - `interface`: neutral TypeScript interface declaration.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `DomModulePlan` for the interface.
///
/// Transformation:
/// - Derives module/output paths from the interface name and maps each
///   supported member independently so one skipped member does not discard the
///   entire module.
pub(in crate::commands::bind) fn map_interface_to_module(
    interface: &TsInterfaceDeclaration,
    direct_calls: bool,
    skipped: &mut Vec<DomSkippedDeclaration>,
    record_parameters: &mut RecordParameterModules<'_>,
    opaque_types: &BTreeSet<String>,
    type_programs: &BTreeMap<String, crate::commands::bind::ts_parser_adapter::TypeProgram>,
    receiver_aliases: &mut BTreeMap<String, BTreeMap<String, String>>,
) -> Option<DomModulePlan> {
    if let Some(TsInterfaceAlias::ReceiverFunction {
        arity,
        returns_void,
        variadic,
        ..
    }) = &interface.alias
    {
        return Some(map_receiver_function(
            interface,
            *arity,
            *returns_void,
            *variadic,
        ));
    }
    if !direct_calls {
        if let Some(alias) = &interface.alias {
            let error = alias.fallback();
            skipped.push(DomSkippedDeclaration {
                source: format!("{}.{}", interface.namespace, interface.name),
                reason: error.reason,
                detail: error.message.clone(),
            });
            return None;
        }
    }
    if !direct_calls && reserved_bridge_interface_reason(&interface.name).is_some() {
        skipped.push(DomSkippedDeclaration {
            source: interface.name.clone(),
            reason: "ts_bindgen.reserved_bridge_interface",
            detail: "interface is owned by a hand-authored Terlan JavaScript bridge wrapper"
                .to_string(),
        });
        return None;
    }

    let namespace = binding_namespace(&interface.namespace);
    let type_name = terlan_type_name(&interface.name);
    let this_type = if interface.type_params.is_empty() {
        TsTypeRef::Named(type_name.clone())
    } else {
        TsTypeRef::Generic {
            name: type_name.clone(),
            args: interface
                .type_params
                .iter()
                .cloned()
                .map(TsTypeRef::Named)
                .collect(),
        }
    };
    let skipped_before = skipped.len();
    if matches!(&interface.alias, Some(TsInterfaceAlias::Object { .. }))
        && interface.type_constraints.iter().any(Option::is_some)
    {
        skipped.push(DomSkippedDeclaration {
            source: format!("{}.{}", interface.namespace, interface.name),
            reason: "ts_bindgen.unsupported_generic_constraint",
            detail: "opaque object binding preserves the type arguments; their declaration bound requires a checked producer".into(),
        });
    }
    let mut members = Vec::new();
    let mut optional_record_methods = Vec::new();
    let mut opaque_setters = BTreeSet::new();
    let mut mapped_indexes = BTreeSet::new();
    let mut closed_lookups = BTreeSet::new();
    let mut unsupported_member_sources = BTreeMap::new();
    for member in &interface.members {
        if !direct_calls {
            if let Some(unsupported) = legacy_method_skip(member) {
                let source = unique_unsupported_member_source(
                    &interface.name,
                    &unsupported,
                    &mut unsupported_member_sources,
                );
                skipped.push(map_unsupported_member(source, &unsupported));
                continue;
            }
        }
        match member {
            TsInterfaceMember::Property(_) if interface.partial_projection.is_some() => continue,
            TsInterfaceMember::Property(property) => {
                if direct_calls {
                    if let Some(plan) = map_indexed_property(
                        &interface.type_params,
                        &interface.type_constraints,
                        property,
                        record_parameters.declarations,
                    ) {
                        members.push(DomMemberPlan::Property(plan));
                        continue;
                    }
                }
                if let Some(mut plan) = map_property(
                    &interface.name,
                    &interface.type_params,
                    &this_type,
                    property,
                    record_parameters.declarations,
                    skipped,
                ) {
                    plan.write_supported &= interface.plain_record
                        || plan.terlan_type.starts_with("std.js.StringKeys[");
                    if direct_calls
                        && interface.plain_record
                        && !property.readonly
                        && (typed_opaque_field(&property.ty, opaque_types)
                            || raw_readonly_array(&property.ty, record_parameters.declarations)
                            || raw_union_field(&property.ty, record_parameters.declarations))
                    {
                        opaque_setters.insert(property.name.as_str());
                    }
                    members.push(DomMemberPlan::Property(plan));
                }
            }
            TsInterfaceMember::Method(method)
                if matches!(method.call_kind, TsCallKind::Index { .. }) =>
            {
                if !mapped_indexes.insert(method.name.as_str()) {
                    continue;
                }
                let conflicting = interface.members.iter().any(|candidate| {
                    matches!(candidate, TsInterfaceMember::Method(other)
                        if matches!(other.call_kind, TsCallKind::Index { .. })
                            && other.name == method.name
                            && (other.call_kind != method.call_kind || other.return_type != method.return_type))
                });
                if conflicting {
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.unsupported_intersected_index",
                        detail: "index signatures with different value or readonly types require a combined contract".into(),
                    });
                    continue;
                }
                members.extend(map_index_members(
                    &interface.name,
                    &this_type,
                    method,
                    skipped,
                ));
            }
            TsInterfaceMember::Method(method) => {
                let module_value;
                let method = if method.call_kind == TsCallKind::ModuleValue {
                    let Some(ty) = record_variants::recursive_unions::raw_value_preserving_aliases(
                        &method.return_type,
                        record_parameters.declarations,
                    ) else {
                        skipped.push(DomSkippedDeclaration {
                            source: format!("{}.{}", interface.name, method.name),
                            reason: "ts_bindgen.unsupported_module_value",
                            detail: "the declared value needs a raw JavaScript representation"
                                .into(),
                        });
                        continue;
                    };
                    module_value = TsMethodDeclaration {
                        return_type: ty,
                        ..method.clone()
                    };
                    &module_value
                } else {
                    method
                };
                if matches!(method.call_kind, TsCallKind::Predicate { .. })
                    && !is_raw_host_value(&method.return_type, record_parameters.declarations)
                {
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.unsupported_type_predicate",
                        detail: "narrowed value needs a raw JavaScript representation".into(),
                    });
                    continue;
                }
                if direct_calls {
                    if let Some(projected) =
                        map_literal_method_result(interface, &this_type, method, type_programs)
                    {
                        if let Some((omitted, base)) = projected.omitted {
                            receiver_aliases
                                .entry(format!("{namespace}.{type_name}"))
                                .or_default()
                                .insert(omitted.terlan_name.clone(), base);
                            members.push(DomMemberPlan::Method(Box::new(omitted)));
                        }
                        members.push(DomMemberPlan::Method(Box::new(projected.literal)));
                        continue;
                    }
                }
                let mut diagnostics = Vec::new();
                let plan = direct_calls
                    .then(|| {
                        key_path_methods::map(interface, &this_type, method)
                            .or_else(|| {
                                partial_record_methods::map(
                                    interface,
                                    &this_type,
                                    method,
                                    record_parameters.declarations,
                                )
                            })
                            .or_else(|| {
                                let plan = map_closed_indexed_method(
                                    interface,
                                    &this_type,
                                    method,
                                    record_parameters.declarations,
                                )?;
                                closed_lookups.insert(method.name.clone());
                                Some(plan)
                            })
                    })
                    .flatten()
                    .or_else(|| {
                        map_method_with_bounds(
                            &interface.name,
                            &this_type,
                            method,
                            direct_calls,
                            direct_calls.then_some(record_parameters.declarations),
                            &mut diagnostics,
                        )
                    });
                let indexed = direct_calls
                    .then(|| {
                        if plan.as_ref().is_some_and(|plan| !plan.partial) {
                            return None;
                        }
                        map_indexed_method(
                            interface,
                            &this_type,
                            method,
                            record_parameters.declarations,
                        )
                    })
                    .flatten();
                if let Some(indexed) = indexed {
                    if let Some(mut without_key) = plan {
                        if without_key.terlan_name != indexed.terlan_name {
                            without_key.partial = false;
                            members.push(DomMemberPlan::Method(Box::new(without_key)));
                        }
                    }
                    members.push(DomMemberPlan::Method(Box::new(indexed)));
                } else if let Some(mut plan) = plan {
                    if method.fixed_key.is_some() && closed_lookups.contains(&method.name) {
                        plan.partial = method.partial;
                    }
                    if let Some(name) = literal_call_name(interface, method) {
                        plan.terlan_name = name;
                    }
                    members.push(DomMemberPlan::Method(Box::new(plan)));
                    skipped.extend(diagnostics);
                } else if let Some(plan) = direct_calls
                    .then(|| {
                        keyed_payload_methods::map(
                            interface,
                            &this_type,
                            method,
                            record_parameters.declarations,
                        )
                    })
                    .flatten()
                {
                    members.push(DomMemberPlan::Method(Box::new(plan)));
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.partial_indexed_payload",
                        detail:
                            "indexed payloads with a raw JavaScript representation are supported"
                                .into(),
                    });
                } else if let Some(plan) = direct_calls
                    .then(|| {
                        conditional_tuple_calls::map(
                            interface,
                            &this_type,
                            method,
                            record_parameters.declarations,
                        )
                    })
                    .flatten()
                {
                    if plan.omittable_record.is_some() {
                        let mut optional_record = plan.clone();
                        optional_record.params[1].optional = true;
                        optional_record_methods
                            .push(DomMemberPlan::Method(Box::new(optional_record)));
                    }
                    members.push(DomMemberPlan::Method(Box::new(plan)));
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.partial_conditional_tuple",
                        detail: "supports raw record arguments and checks when they may be omitted"
                            .into(),
                    });
                } else if let Some((plan, _)) = direct_calls
                    .then(|| {
                        record_parameters.project(
                            &interface.namespace,
                            &interface.name,
                            &this_type,
                            method,
                        )
                    })
                    .flatten()
                {
                    members.push(DomMemberPlan::Method(Box::new(plan)));
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.partial_record_union",
                        detail: "operation accepts generated record constructors; the general TypeScript signature remains incomplete".into(),
                    });
                } else if let Some(plan) = direct_calls
                    .then(|| application_method(interface, &this_type, method, opaque_types))
                    .flatten()
                {
                    members.push(DomMemberPlan::Method(Box::new(plan)));
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.requires_method_application",
                        detail: "operation requires a generated application proving its argument and result types".into(),
                    });
                } else {
                    skipped.extend(diagnostics);
                }
            }
            TsInterfaceMember::Unsupported(unsupported) => {
                let source = unique_unsupported_member_source(
                    &interface.name,
                    unsupported,
                    &mut unsupported_member_sources,
                );
                skipped.push(map_unsupported_member(source, unsupported));
            }
        }
    }

    members.extend(optional_record_methods);
    let module_path = format!("{namespace}.{type_name}");
    let source_dir = namespace_to_source_dir(namespace);
    if direct_calls {
        if let Some(promise) =
            inherited_promise_identity(interface, &members, record_parameters.declarations)
        {
            members.push(promise);
        }
        if let Some(from_entries) = record_variants::readonly_record_entries(
            interface,
            &type_name,
            record_parameters.declarations,
        ) {
            members.push(DomMemberPlan::Method(Box::new(from_entries)));
        }
    }
    let constructible = interface.plain_record
        && skipped_before == skipped.len()
        && members.iter().all(|member| matches!(member, DomMemberPlan::Property(property) if property.write_supported));
    let record_variants = if direct_calls && !constructible {
        record_variants::interface_constructors(interface, record_parameters.declarations)
    } else {
        Vec::new()
    };
    // A setter for a nested object does not change existing constructor arities.
    for member in &mut members {
        if let DomMemberPlan::Property(property) = member {
            property.write_supported |= opaque_setters.contains(property.js_name.as_str());
        }
    }
    let alias_target = match &interface.alias {
        Some(TsInterfaceAlias::Callable {
            optional_callback: Some(callback),
            ..
        }) => record_variants::recursive_unions::raw_callback(
            callback,
            record_parameters.declarations,
        )
        .and_then(|raw| map_ts_type_to_terlan(&raw).terlan_type),
        _ => None,
    };
    let type_constraints = if interface.raw_record_constructor {
        let Some(constraints) = mapped_scalar_constraints(&interface.type_constraints) else {
            skipped.push(DomSkippedDeclaration {
                source: module_path.clone(),
                reason: "ts_bindgen.unsupported_generic_constraint",
                detail: "the record constructor bound has no checked Terlan representation".into(),
            });
            return None;
        };
        constraints
    } else {
        let bounds = keyed_record_views::object_constraints(&interface.type_constraints)
            .filter(|_| {
                direct_calls
                    && interface.members.iter().any(|member| {
                        let references = |ty| {
                            keyed_record_views::references_view(ty, record_parameters.declarations)
                        };
                        match member {
                            TsInterfaceMember::Property(property) => references(&property.ty),
                            TsInterfaceMember::Method(method) => {
                                references(&method.return_type)
                                    || method
                                        .params
                                        .iter()
                                        .any(|parameter| references(&parameter.ty))
                            }
                            TsInterfaceMember::Unsupported(_) => false,
                        }
                    })
            })
            .unwrap_or_default();
        keyed_record_views::bind_receiver_bounds(&mut members, &interface.type_params, &bounds);
        bounds
    };
    Some(DomModulePlan {
        object_type: direct_calls && interface.structural_record && alias_target.is_none(),
        record_parameter: false,
        constructible,
        callback_mixin: !matches!(interface.alias, Some(TsInterfaceAlias::Object { .. })),
        record_variants,
        module_path: module_path.clone(),
        source_interface: interface.name.clone(),
        doc: interface.doc.clone(),
        type_name: type_name.clone(),
        type_params: interface.type_params.clone(),
        type_constraints,
        host_parents: if direct_calls && alias_target.is_none() {
            interface
                .parents
                .iter()
                .filter_map(|parent| match parent {
                    TsTypeRef::Named(_) | TsTypeRef::Generic { .. } => {
                        map_ts_type_to_terlan(parent).terlan_type
                    }
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        },
        alias_target,
        source_path: format!("{source_dir}/{type_name}.terl"),
        test_path: format!("{source_dir}/{type_name}Test.terl"),
        members,
    })
}

pub(in crate::commands::bind) struct LiteralMethodResult {
    literal: DomMethodPlan,
    omitted: Option<(DomMethodPlan, String)>,
}

pub(in crate::commands::bind) fn map_literal_method_result(
    interface: &TsInterfaceDeclaration,
    receiver: &TsTypeRef,
    method: &TsMethodDeclaration,
    programs: &BTreeMap<String, crate::commands::bind::ts_parser_adapter::TypeProgram>,
) -> Option<LiteralMethodResult> {
    let namespace = binding_namespace(&interface.namespace);
    let owner = format!("{namespace}.{}", terlan_type_name(&interface.name));
    let program =
        crate::commands::bind::ts_parser_adapter::literal_method_program_name(&owner, method)?;
    if !programs.contains_key(&program) {
        return None;
    }
    let [parameter] = method.params.as_slice() else {
        return None;
    };
    let TsTypeRef::StringLiteral(key) = &parameter.ty else {
        return None;
    };
    let arguments = interface.type_params.join(", ");
    let name = serde_json::to_string(&program).ok()?;
    let result = format!("std.js.TypeScript.Evaluate[Atom[{name}], {{{arguments}}}]");
    let mut shape = method.clone();
    shape.params.clear();
    shape.fixed_key = Some(key.clone());
    let mut literal = map_method_contract(
        &interface.name,
        receiver,
        &shape,
        false,
        None,
        Some(result),
        &mut Vec::new(),
    )?;
    literal.partial = method.partial;
    let can_omit = parameter.optional
        && !interface.members.iter().any(|other| {
            matches!(other, TsInterfaceMember::Method(other)
            if !std::ptr::eq(other, method)
                && other.name == method.name
                && other.params.iter().all(|arg| arg.optional || arg.rest))
        });
    let omitted = can_omit
        .then(|| {
            let base = source_name_to_terlan_identifier(&method.name);
            let suffix = source_name_to_terlan_identifier(&parameter.name);
            let mut omitted = literal.clone();
            omitted.fixed_key = None;
            omitted.terlan_name = format!("{base}_without_{suffix}");
            (omitted, base)
        })
        .filter(|(omitted, _)| {
            !interface.members.iter().any(|other| {
                matches!(other, TsInterfaceMember::Method(other)
                if source_name_to_terlan_identifier(&other.name) == omitted.terlan_name)
            })
        });
    Some(LiteralMethodResult { literal, omitted })
}

/// Keep the broad callable's name when a Boolean literal selects another result.
pub(in crate::commands::bind) fn literal_call_name(
    interface: &TsInterfaceDeclaration,
    method: &TsMethodDeclaration,
) -> Option<String> {
    if method.call_kind != TsCallKind::Call {
        return None;
    }
    let (index, param) = method.params.iter().enumerate().find(|(_, param)| {
        matches!(
            param.ty,
            TsTypeRef::BrandedPrimitive {
                primitive: TsPrimitiveType::Boolean,
                ..
            }
        )
    })?;
    let broad = interface.members.iter().any(|member| {
        let TsInterfaceMember::Method(other) = member else {
            return false;
        };
        other.call_kind == TsCallKind::Call
            && other.params.len() == method.params.len()
            && other.params.get(index).is_some_and(|candidate| {
                candidate.name == param.name
                    && candidate.ty == TsTypeRef::Primitive(TsPrimitiveType::Boolean)
            })
    });
    broad.then(|| {
        format!(
            "call_with_{}",
            source_name_to_terlan_identifier(&param.name)
        )
    })
}

pub(in crate::commands::bind) fn map_receiver_function(
    interface: &TsInterfaceDeclaration,
    arity: usize,
    returns_void: bool,
    variadic: bool,
) -> DomModulePlan {
    let namespace = &interface.namespace;
    let type_name = &interface.name;
    let module_path = format!("{namespace}.{type_name}");
    let source_dir = namespace_to_source_dir(namespace);
    let result = if returns_void {
        "std.core.Unit"
    } else {
        "Result"
    };
    let mut arguments = interface.type_params[..=arity].to_vec();
    if variadic {
        let rest = &mut arguments[arity];
        *rest = format!("std.js.Array[{rest}]");
    }
    let parameter = |name: String, ty: String| DomParamPlan {
        js_name: name.clone(),
        terlan_name: name,
        optional: false,
        rest: false,
        skip_inference: false,
        terlan_type: ty,
        optional_alternatives: Vec::new(),
    };
    let operation = |name: &str, kind, params, return_type| {
        DomMemberPlan::Method(Box::new(DomMethodPlan {
            partial: false,
            explicit_receiver: None,
            fixed_key: None,
            fixed_key_prefix: Vec::new(),
            index_template: None,
            call_kind: kind,
            type_params: Vec::new(),
            type_constraints: Vec::new(),
            callable_bounds: Vec::new(),
            record_bounds: Vec::new(),
            property_key_bounds: Vec::new(),
            object_bounds: Vec::new(),
            field_projections: Vec::new(),
            string_key_bounds: Vec::new(),
            raw_value_bounds: Vec::new(),
            omittable_record: None,
            payload_bound: None,
            application: None,
            record_guard: None,
            string_templates: None,
            js_name: String::new(),
            terlan_name: name.into(),
            doc: None,
            optional: false,
            params,
            return_type,
            undefined_only: false,
        }))
    };
    let constructor = operation(
        "from_function",
        TsCallKind::ReceiverFactory {
            returns_void,
            variadic,
        },
        vec![parameter(
            "callback".into(),
            format!("({}) -> {result}", arguments.join(", ")),
        )],
        format!("{type_name}[{}]", interface.type_params.join(", ")),
    );
    let call = operation(
        "call_with_receiver",
        TsCallKind::ReceiverCall { variadic },
        arguments
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let parameter_name = if index == 0 {
                    "this_value".into()
                } else if variadic && index == arity {
                    "arguments".into()
                } else {
                    format!("argument_{index}")
                };
                parameter(parameter_name, name.clone())
            })
            .collect(),
        result.into(),
    );
    DomModulePlan {
        object_type: false,
        constructible: false,
        callback_mixin: false,
        record_parameter: false,
        record_variants: Vec::new(),
        source_interface: "callback.receiver".into(),
        doc: Some("JavaScript function with a declared receiver.".into()),
        type_name: type_name.clone(),
        type_params: interface.type_params.clone(),
        type_constraints: Vec::new(),
        host_parents: Vec::new(),
        alias_target: None,
        source_path: format!("{source_dir}/{type_name}.terl"),
        test_path: format!("{source_dir}/{type_name}Test.terl"),
        module_path,
        members: vec![constructor, call],
    }
}

pub(in crate::commands::bind) fn legacy_method_skip(
    member: &TsInterfaceMember,
) -> Option<TsUnsupportedMember> {
    if let TsInterfaceMember::Method(method) = member {
        if matches!(method.call_kind, TsCallKind::Predicate { .. }) {
            return Some(TsUnsupportedMember {
                source: method.name.clone(),
                optional_property: false,
                reason: "ts_bindgen.unsupported_type",
                detail: "TypeScript type shape is outside the first DOM binding slice".into(),
            });
        }
    }
    if matches!(member, TsInterfaceMember::Method(method) if matches!(method.call_kind, TsCallKind::Index { .. }))
    {
        return Some(TsUnsupportedMember {
            source: "index_signature".into(),
            optional_property: false,
            reason: "ts_bindgen.unsupported_interface_signature",
            detail: "only named properties and methods are supported".into(),
        });
    }
    let reason = "ts_bindgen.unsupported_generic_constraint";
    let source = match member {
        TsInterfaceMember::Method(method) if method.call_kind != TsCallKind::Method => &method.name,
        TsInterfaceMember::Unsupported(member)
            if matches!(
                member.source.as_str(),
                "call_signature" | "construct_signature"
            ) =>
        {
            &member.source
        }
        TsInterfaceMember::Method(method)
            if method.type_constraints.iter().any(Option::is_some) =>
        {
            &method.name
        }
        TsInterfaceMember::Unsupported(member) if member.reason == reason => &member.source,
        _ => return None,
    };
    let (reason, detail) = if matches!(source.as_str(), "call_signature" | "construct_signature") {
        (
            "ts_bindgen.unsupported_interface_signature",
            "only named properties and methods are supported",
        )
    } else {
        (reason, "generic method constraints must not be erased")
    };
    Some(TsUnsupportedMember {
        source: source.into(),
        optional_property: false,
        reason,
        detail: detail.into(),
    })
}
