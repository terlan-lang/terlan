use super::*;

// Named tuples have no independent documentation slot for fields.
pub(in crate::commands::bind) fn document_record_fields(
    module: &mut DomModulePlan,
    fields: &[(String, String)],
) {
    for (name, doc) in fields {
        if let Some(property) = module.members.iter_mut().find_map(|member| match member {
            DomMemberPlan::Property(property) if property.js_name == *name => Some(property),
            _ => None,
        }) {
            property.doc = Some(doc.clone());
        } else {
            let name = crate::terlan_hir::source_name_to_terlan_identifier(name);
            let type_doc = module.doc.get_or_insert_with(String::new);
            if !type_doc.is_empty() {
                type_doc.push_str("\n\n");
            }
            type_doc.push_str(&format!("@property {name} {doc}"));
        }
    }
}

pub(in crate::commands::bind) fn mapped_scalar_constraints(
    constraints: &[Option<TsTypeRef>],
) -> Option<Vec<Option<String>>> {
    constraints
        .iter()
        .map(|constraint| match constraint {
            None => Some(None),
            Some(ty @ TsTypeRef::Primitive(kind)) if *kind != TsPrimitiveType::Void => {
                Some(Some(map_ts_type_to_terlan(ty).terlan_type?))
            }
            Some(_) => None,
        })
        .collect()
}

pub(in crate::commands::bind) fn refers_to_bounded_method_callback<'a>(
    mut alias: &'a TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &'a TsDeclaration>,
) -> bool {
    let mut visited = BTreeSet::new();
    loop {
        match &alias.ty {
            TsTypeRef::MethodCallback { .. } => {
                return alias.type_constraints.iter().any(Option::is_some);
            }
            TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } if visited.insert(name) => {
                let Some(TsDeclaration::TypeAlias(target)) = declarations.get(name) else {
                    return false;
                };
                alias = target;
            }
            _ => return false,
        }
    }
}

pub(in crate::commands::bind) fn primitive_identity(
    primitive: TsPrimitiveType,
) -> Option<DomMemberPlan> {
    let name = match primitive {
        TsPrimitiveType::String => "as_string",
        TsPrimitiveType::Number => "as_number",
        TsPrimitiveType::Boolean => "as_bool",
        TsPrimitiveType::BigInt => "as_big_int",
        TsPrimitiveType::Void => unreachable!("void cannot carry a primitive brand"),
    };
    let return_type = map_ts_type_to_terlan(&TsTypeRef::Primitive(primitive)).terlan_type?;
    Some(identity_member(
        name,
        return_type,
        "Returns the underlying JavaScript primitive.",
    ))
}

pub(in crate::commands::bind) fn primitive_narrowing(
    primitive: TsPrimitiveType,
) -> Option<DomMemberPlan> {
    let DomMemberPlan::Method(mut method) = primitive_identity(primitive)? else {
        unreachable!("primitive identity is a method");
    };
    method.return_type = format!("std.core.Option[{}]", method.return_type);
    method.call_kind = TsCallKind::PrimitiveNarrow;
    method.js_name = match primitive {
        TsPrimitiveType::String => "string",
        TsPrimitiveType::Number => "number",
        TsPrimitiveType::Boolean => "boolean",
        TsPrimitiveType::BigInt => "bigint",
        TsPrimitiveType::Void => unreachable!("void is not a primitive value"),
    }
    .into();
    method.undefined_only = true;
    method.doc = Some("Returns the JavaScript primitive when the value has this type.".into());
    Some(DomMemberPlan::Method(method))
}

pub(in crate::commands::bind) fn inherited_promise_identity(
    interface: &TsInterfaceDeclaration,
    members: &[DomMemberPlan],
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMemberPlan> {
    let mut promises = interface.parents.iter().filter_map(|parent| match parent {
        TsTypeRef::Generic { name, args } if name == "Promise" => match args.as_slice() {
            [value] => Some((parent, value)),
            _ => None,
        },
        _ => None,
    });
    let (parent, value) = promises.next()?;
    if promises.next().is_some()
        || members.iter().any(|member| match member {
            DomMemberPlan::Property(property) => property.terlan_name == "as_promise",
            DomMemberPlan::Method(method) => method.terlan_name == "as_promise",
        })
        || !record_variants::recursive_unions::is_raw_generic_value(
            value,
            declarations,
            &interface.type_params,
        )
    {
        return None;
    }
    let result = map_ts_type_to_terlan(parent).terlan_type?;
    Some(identity_member(
        "as_promise",
        result,
        "Uses the same JavaScript value through its Promise type.",
    ))
}

pub(in crate::commands::bind) fn branded_callable_view(
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<String> {
    if !alias.type_params.is_empty() {
        return None;
    }
    let TsTypeRef::Intersection(parts) = &alias.ty else {
        return None;
    };
    let [left, right] = parts.as_slice() else {
        return None;
    };
    let private_brand = |value: &TsTypeRef| {
        value.record_fields().is_some_and(|fields| {
            fields.iter().all(|field| field.private_symbol)
                && fields.iter().any(|field| !field.optional)
        })
    };
    let mut callback = match (private_brand(left), private_brand(right)) {
        (true, false) => right.clone(),
        (false, true) => left.clone(),
        _ => return None,
    };
    let mut visited = BTreeSet::new();
    loop {
        let (name, args) = match &callback {
            TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. } => break,
            TsTypeRef::Named(name) => (name, &[][..]),
            TsTypeRef::Generic { name, args } => (name, args.as_slice()),
            _ => return None,
        };
        let TsDeclaration::TypeAlias(target) = declarations.get(name)? else {
            return None;
        };
        if !visited.insert(name.clone())
            || target.type_params.len() != args.len()
            || target.type_constraints.iter().any(Option::is_some)
        {
            return None;
        }
        let mut body = target.ty.clone();
        crate::commands::bind::ts_parser_adapter::specialize_type_arguments(
            &mut body,
            &target.type_params,
            args,
        );
        callback = body;
    }
    if !is_raw_host_value(&callback, declarations) {
        return None;
    }
    map_ts_type_to_terlan(&callback).terlan_type
}

pub(in crate::commands::bind) fn identity_member(
    name: &str,
    return_type: String,
    doc: &str,
) -> DomMemberPlan {
    DomMemberPlan::Method(Box::new(DomMethodPlan {
        partial: false,
        explicit_receiver: None,
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        index_template: None,
        call_kind: TsCallKind::Identity,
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
        doc: Some(doc.into()),
        optional: false,
        params: Vec::new(),
        return_type,
        undefined_only: false,
    }))
}

pub(in crate::commands::bind) fn projected_index_members(
    module: &str,
    parameters: &[String],
    constraints: &[Option<String>],
    writable: bool,
) -> Vec<DomMemberPlan> {
    let key =
        record_narrowing::fresh_name("Key", |name| !parameters.iter().any(|param| param == name));
    let receiver = if parameters.is_empty() {
        module.into()
    } else {
        format!("{module}[{}]", parameters.join(", "))
    };
    let DomMemberPlan::Method(mut method) = identity_member(
        "get_string_index",
        format!("std.js.Record.ReadIndex[{receiver}, {key}]"),
        "Reads the original JavaScript value for a key in the projected record.",
    ) else {
        unreachable!("an intrinsic is a binding method");
    };
    method.call_kind = TsCallKind::Index {
        readonly: !writable,
    };
    method.js_name = "[string]".into();
    // Computed aliases resolve to structural types. Qualify the operation
    // by its module so dispatch does not need to recover the alias from its result.
    method.explicit_receiver = Some(receiver.clone());
    method.type_params = parameters.to_vec();
    method.type_params.push(key.clone());
    method.type_constraints = constraints.to_vec();
    method.type_constraints.push(None);
    method.string_key_bounds = vec![[receiver.clone(), key.clone()]];
    method.params.push(DomParamPlan {
        js_name: "key".into(),
        terlan_name: "key".into(),
        optional: false,
        rest: false,
        skip_inference: false,
        optional_alternatives: Vec::new(),
        terlan_type: key.clone(),
    });
    if !writable {
        return vec![DomMemberPlan::Method(method)];
    }
    let mut setter = method.clone();
    setter.terlan_name = "set_string_index".into();
    setter.doc = Some("Writes a value compatible with every field selected by the key.".into());
    setter.call_kind = TsCallKind::IndexSet;
    setter.return_type = "std.core.Unit".into();
    setter.params.push(DomParamPlan {
        js_name: "value".into(),
        terlan_name: "value".into(),
        optional: false,
        rest: false,
        skip_inference: true,
        optional_alternatives: Vec::new(),
        terlan_type: format!("std.js.Record.WriteIndex[{receiver}, {key}]"),
    });
    vec![DomMemberPlan::Method(method), DomMemberPlan::Method(setter)]
}

pub(in crate::commands::bind) fn string_template_parser(
    module: &str,
    templates: Vec<Vec<String>>,
) -> DomMemberPlan {
    let DomMemberPlan::Method(mut parser) = identity_member(
        "from_string",
        format!("std.core.Option[{module}]"),
        "Returns the input string when it matches the declared TypeScript template.",
    ) else {
        unreachable!("identity is a native method");
    };
    parser.call_kind = TsCallKind::StringNarrow;
    parser.undefined_only = true;
    parser.string_templates = Some(templates);
    parser.params.push(DomParamPlan {
        js_name: "value".into(),
        terlan_name: "value".into(),
        terlan_type: "std.js.String.JsString".into(),
        optional: false,
        rest: false,
        skip_inference: false,
        optional_alternatives: Vec::new(),
    });
    DomMemberPlan::Method(parser)
}

pub(in crate::commands::bind) fn map_tuple_pack(
    alias: &TsTypeAliasDeclaration,
    elements: &[TsTupleElement],
    module_path: &str,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomMethodPlan> {
    let failure = |skipped: &mut Vec<DomSkippedDeclaration>, detail: &str| {
        skipped.push(DomSkippedDeclaration {
            source: qualified_alias_source(alias),
            reason: "ts_bindgen.unsupported_tuple_shape",
            detail: detail.into(),
        });
        None
    };
    if alias
        .type_constraints
        .iter()
        .flatten()
        .any(|constraint| *constraint != TsTypeRef::CallableBound)
    {
        return failure(
            skipped,
            "tuple pack requires enforcement of the alias type constraints",
        );
    }
    if elements.iter().any(|element| element.optional)
        || elements.iter().filter(|element| element.rest).count() > 1
    {
        return failure(
            skipped,
            "tuple pack requires fixed slots and at most one homogeneous rest slot",
        );
    }
    let mut names = BTreeSet::new();
    let mut params = Vec::new();
    for (index, element) in elements.iter().enumerate() {
        if element.rest
            && !matches!(&element.ty, TsTypeRef::Array(_))
            && !matches!(&element.ty, TsTypeRef::Generic { name, args } if matches!(name.as_str(), "Array" | "ReadonlyArray") && args.len() == 1)
        {
            return failure(
                skipped,
                "tuple rest slot requires a native array element type",
            );
        }
        let terlan_type = mapped_type_or_skip(
            format!("{} slot {index}", qualified_alias_source(alias)),
            map_ts_type_to_terlan(&element.ty),
            skipped,
        )?;
        if terlan_type.contains("Option[") {
            return failure(
                skipped,
                "tuple pack requires direct JavaScript values in its slots",
            );
        }
        let name = element
            .label
            .clone()
            .unwrap_or_else(|| format!("item_{index}"));
        let mut terlan_name = source_name_to_terlan_identifier(&name);
        while !names.insert(terlan_name.clone()) {
            terlan_name.push('_');
        }
        params.push(DomParamPlan {
            js_name: name,
            terlan_name,
            optional: false,
            rest: element.rest,
            skip_inference: false,
            terlan_type,
            optional_alternatives: Vec::new(),
        });
    }
    let return_type = if alias.type_params.is_empty() {
        module_path.into()
    } else {
        format!("{module_path}[{}]", alias.type_params.join(", "))
    };
    Some(DomMethodPlan {
        explicit_receiver: None,
        partial: false,
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        index_template: None,
        call_kind: TsCallKind::TuplePack,
        type_params: Vec::new(),
        type_constraints: Vec::new(),
        callable_bounds: alias
            .type_params
            .iter()
            .zip(&alias.type_constraints)
            .filter(|(_, constraint)| matches!(constraint, Some(TsTypeRef::CallableBound)))
            .map(|(name, _)| name.clone())
            .collect(),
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
        js_name: "pack".into(),
        terlan_name: "pack".into(),
        doc: None,
        optional: false,
        params,
        return_type,
        undefined_only: false,
    })
}

/// Returns a source label for a namespace-qualified alias.
pub(in crate::commands::bind) fn qualified_alias_source(alias: &TsTypeAliasDeclaration) -> String {
    if alias.namespace.is_empty() {
        alias.name.clone()
    } else {
        format!("{}.{}", alias.namespace, alias.name)
    }
}

/// Returns why a TypeScript interface is reserved for a hand-authored bridge.
///
/// Inputs:
/// - `name`: TypeScript interface name.
///
/// Output:
/// - Skip reason detail when the interface must not be generated.
/// - `None` when normal generation may continue.
///
/// Transformation:
/// - Protects Terlan-owned bridge modules from full `lib.es5.d.ts` generation
///   while still recording a stable skip row for absent TypeScript interfaces.
pub(in crate::commands::bind) fn reserved_bridge_interface_reason(
    name: &str,
) -> Option<&'static str> {
    match name {
        "Array" | "ArrayConstructor" | "String" | "StringConstructor" | "Number"
        | "NumberConstructor" | "Promise" | "PromiseConstructor" => {
            Some("hand-authored bridge wrapper")
        }
        _ => None,
    }
}
