use super::*;

/// Maps one TypeScript type alias into a generated Terlan module plan.
///
/// Inputs:
/// - `alias`: neutral TypeScript type alias declaration.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `DomModulePlan` for aliases whose target type maps conservatively.
/// - `None` with a skip diagnostic when the target type is unsupported.
///
/// Transformation:
/// - Emits one module per namespace alias, using `pub type Name = Target.` as
///   the generated Terlan surface.
pub(in crate::commands::bind) fn map_type_alias_to_module(
    alias: &TsTypeAliasDeclaration,
    declaration_graph: bool,
    method_query: Option<&(String, DomMethodPlan)>,
    witness: bool,
    record_modules: &mut RecordParameterModules<'_>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomModulePlan> {
    let type_declarations = record_modules.declarations;
    if alias.imported {
        skipped.push(DomSkippedDeclaration {
            source: qualified_alias_source(alias),
            reason: "ts_bindgen.unresolved_type_reference",
            detail: "imported alias must be resolved through the declaration graph".into(),
        });
        return None;
    }
    if declaration_graph {
        if let Some(module) = keyed_record_views::map(alias, record_modules) {
            return Some(module);
        }
    }
    let record_property_projection = declaration_graph
        .then(|| conditional_tuple_calls::record_property_alias(alias, type_declarations))
        .flatten();
    let indexes = record_property_projection.is_some();
    let record_projection = record_property_projection.or_else(|| {
        declaration_graph
            .then(|| {
                record_index_aliases::map(alias, type_declarations)
                    .or_else(|| constructor_aliases::map(alias, type_declarations))
            })
            .flatten()
    });
    let has_bounded_record_arm = matches!(&alias.ty, TsTypeRef::Union(arms)
        if arms.iter().any(|arm| matches!(arm, TsTypeRef::Generic { name, .. }
            if matches!(type_declarations.get(name), Some(TsDeclaration::Interface(record))
                if record.raw_record_constructor && record.type_constraints.iter().any(Option::is_some)))));
    let type_constraints = if let Some((_, constraints)) = &record_projection {
        constraints.clone()
    } else if has_bounded_record_arm {
        mapped_scalar_constraints(&alias.type_constraints)?
    } else if refers_to_bounded_method_callback(alias, type_declarations) {
        let mut constraints = Vec::new();
        for bound in &alias.type_constraints {
            let mapped = match bound {
                None => None,
                Some(ty @ (TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. }))
                    if declaration_graph && name.contains('.') =>
                {
                    Some(mapped_type_or_skip(
                        qualified_alias_source(alias),
                        map_ts_type_to_terlan(ty),
                        skipped,
                    )?)
                }
                Some(_) => {
                    skipped.push(DomSkippedDeclaration {
                        source: qualified_alias_source(alias),
                        reason: "ts_bindgen.unsupported_generic_constraint",
                        detail: "the method callback bound has no checked Terlan representation"
                            .into(),
                    });
                    return None;
                }
            };
            constraints.push(mapped);
        }
        constraints
    } else {
        keyed_record_views::object_constraints(&alias.type_constraints)
            .filter(|_| {
                declaration_graph
                    && keyed_record_views::references_view(&alias.ty, type_declarations)
            })
            .unwrap_or_default()
    };
    let namespace = binding_namespace(&alias.namespace);
    let type_name = terlan_type_name(&alias.name);
    let module_path = format!("{namespace}.{type_name}");
    let source_dir = namespace_to_source_dir(namespace);
    let source = qualified_alias_source(alias);
    let mut record_variants =
        record_variants::mapped_field_constructors(&alias.record_fields, type_declarations);
    if let Some(fields) = alias.specialized_record_fields.as_deref().or_else(|| {
        alias
            .record_selection
            .then_some(alias.record_fields.as_slice())
    }) {
        if let Some(constructor) = record_variants::mapped_record_constructor(
            fields,
            type_declarations,
            alias.query_record_constructor,
        ) {
            record_variants.push(constructor);
        } else {
            skipped.push(DomSkippedDeclaration {
                source: source.clone(),
                reason: "ts_bindgen.unsupported_record_input",
                detail: "selected field has no checked JavaScript input representation".into(),
            });
        }
    }
    if alias.query_record_constructor && record_variants.is_empty() {
        return None;
    }
    let exact_constructor = (declaration_graph && alias.type_params.is_empty())
        .then(|| record_variants::literal_tree(&alias.ty))
        .flatten();
    let recursive_constructors = (declaration_graph && alias.type_params.is_empty())
        .then(|| {
            record_variants::recursive_unions::constructors(
                &alias.ty,
                &module_path,
                type_declarations,
                skipped,
            )
        })
        .flatten();
    let recursive_host_union = recursive_constructors
        .as_ref()
        .is_some_and(|variants| variants.iter().all(|variant| !variant.partial));
    let string_literals = (declaration_graph && alias.type_params.is_empty())
        .then(|| record_variants::string_literals(&alias.ty))
        .flatten();
    let string_templates = (declaration_graph && alias.type_params.is_empty())
        .then(|| alias.ty.string_templates())
        .flatten();
    let discriminated = declaration_graph
        .then(|| record_variants::discriminated_constructors(alias, type_declarations))
        .flatten();
    let exclusive_target = alias.closed_record_union.as_ref().unwrap_or(&alias.ty);
    let exclusive_constructors = (declaration_graph && alias.type_params.is_empty())
        .then(|| record_variants::exclusive_constructors(exclusive_target, type_declarations))
        .flatten();
    let has_exclusive_cases = exclusive_constructors.is_some();
    let open_exclusive_cases = declaration_graph
        && alias.open_exclusive_record
        && exclusive_target.exclusive_record_cases().is_some();
    let bounded_discriminated = declaration_graph
        && alias.dependent_record
        && alias.ty.record_discriminant().is_some()
        && !alias.type_params.is_empty();
    let has_discriminated = discriminated.is_some() || bounded_discriminated;
    let indexed_record = declaration_graph
        .then(|| indexed_records::project(alias, &module_path, type_declarations, skipped))
        .flatten();
    let indexed_object = indexed_record.is_some();
    let branded_callable = declaration_graph
        .then(|| branded_callable_view(alias, type_declarations))
        .flatten();
    let (alias_target, mut members) = match (method_query, witness, exact_constructor, &alias.ty) {
        (Some((callback, method)), _, _, _) => (
            Some(callback.clone()),
            vec![DomMemberPlan::Method(Box::new(method.clone()))],
        ),
        (None, _, _, _) if branded_callable.is_some() => (
            None,
            vec![identity_member(
                "as_callback",
                branded_callable.unwrap(),
                "Uses the same branded JavaScript function through its callback signature.",
            )],
        ),
        (None, true, _, _) => (None, Vec::new()),
        (None, false, _, _) if record_projection.is_some() => {
            (record_projection.map(|(target, _)| target), Vec::new())
        }
        (None, false, _, TsTypeRef::Record(_) | TsTypeRef::ProjectedRecord(_))
            if alias.query_record_constructor =>
        {
            (None, Vec::new())
        }
        (None, false, Some(constructor), _) => {
            record_variants.push(constructor);
            (None, Vec::new())
        }
        (None, false, None, _) if discriminated.is_some() => {
            record_variants.extend(discriminated.unwrap());
            let target = if alias.closed_record_union.is_some() {
                Some(mapped_type_or_skip(
                    source.clone(),
                    map_ts_type_to_terlan(&alias.ty),
                    skipped,
                )?)
            } else {
                None
            };
            (target, Vec::new())
        }
        (None, false, None, _) if bounded_discriminated => {
            skipped.push(DomSkippedDeclaration {
                source: source.clone(),
                reason: "ts_bindgen.unsupported_record_input",
                detail: "record constructors require a checked application of the declared bounds"
                    .into(),
            });
            (None, Vec::new())
        }
        (None, false, None, _) if has_exclusive_cases => {
            record_variants.extend(exclusive_constructors.unwrap());
            let target = if alias.closed_record_union.is_some() {
                Some(mapped_type_or_skip(
                    source.clone(),
                    map_ts_type_to_terlan(&alias.ty),
                    skipped,
                )?)
            } else {
                None
            };
            (target, Vec::new())
        }
        (None, false, None, _) if open_exclusive_cases => {
            skipped.push(DomSkippedDeclaration {
                source: source.clone(),
                reason: "ts_bindgen.unsupported_record_input",
                detail: "exclusive record constructors require a checked concrete application"
                    .into(),
            });
            (None, Vec::new())
        }
        (None, false, None, _) if indexed_object => {
            let (indexed_members, empty) = indexed_record.expect("indexed object plan");
            record_variants.extend(empty);
            (None, indexed_members)
        }
        (None, false, None, _) if recursive_constructors.is_some() => {
            record_variants.extend(recursive_constructors.unwrap());
            (None, Vec::new())
        }
        (None, false, None, _) if string_literals.is_some() => {
            record_variants.extend(string_literals.unwrap());
            (None, vec![primitive_identity(TsPrimitiveType::String)?])
        }
        (None, false, None, _) if string_templates.is_some() => (
            None,
            vec![
                string_template_parser(&module_path, string_templates.unwrap()),
                primitive_identity(TsPrimitiveType::String)?,
            ],
        ),
        (None, false, None, TsTypeRef::BrandedPrimitive { name, primitive })
            if declaration_graph && name == &module_path =>
        {
            (None, vec![primitive_identity(*primitive)?])
        }
        (None, false, None, TsTypeRef::Record(fields))
            if declaration_graph && alias.host_record =>
        {
            let Some((constructor, members)) = record_variants::host_record(fields) else {
                skipped.push(DomSkippedDeclaration {
                    source,
                    reason: "ts_bindgen.unsupported_record_input",
                    detail:
                        "record has a required field without a checked JavaScript representation"
                            .into(),
                });
                return None;
            };
            for field in fields {
                if !members.iter().any(|member| matches!(member, DomMemberPlan::Property(property) if property.js_name == field.name)) {
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", alias.name, field.name),
                        reason: "ts_bindgen.partial_record_field",
                        detail: "record field requires an unsupported JavaScript representation".into(),
                    });
                }
            }
            record_variants.push(constructor);
            (None, members)
        }
        (None, false, None, TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements))
            if declaration_graph
                && (elements.is_empty() || elements.iter().any(|element| element.rest)) =>
        {
            (
                None,
                vec![DomMemberPlan::Method(Box::new(map_tuple_pack(
                    alias,
                    elements,
                    &module_path,
                    skipped,
                )?))],
            )
        }
        _ => {
            let mapped = map_ts_type_to_terlan(&alias.ty);
            if let Some(skip) = mapped.skipped.first() {
                if let Some(call) = declaration_graph
                    .then(|| indexed_callbacks::map(alias, &module_path, type_declarations))
                    .flatten()
                {
                    (None, vec![DomMemberPlan::Method(Box::new(call))])
                } else if !declaration_graph
                    || !alias.dependent_record
                    || alias.type_params.is_empty()
                {
                    skipped.push(DomSkippedDeclaration {
                        source,
                        reason: skip.reason,
                        detail: format!("unsupported type alias target {}", skip.source),
                    });
                    return None;
                } else {
                    skipped.push(DomSkippedDeclaration {
                        source: source.clone(),
                        reason: "ts_bindgen.unavailable_computed_record_fields",
                        detail: "dependent record fields need a checked concrete application"
                            .into(),
                    });
                    (None, Vec::new())
                }
            } else {
                (Some(mapped.terlan_type?), Vec::new())
            }
        }
    };
    let has_presence = declaration_graph
        && alias
            .closed_record_union
            .as_ref()
            .unwrap_or(&alias.ty)
            .record_presence_discriminant()
            .is_some();
    let receiver = TsTypeRef::Named(module_path.clone());
    let has_alias_operations = alias_target.is_some() || has_discriminated || has_presence;
    if has_alias_operations {
        if declaration_graph && alias_target.is_some() {
            variadic_calls::project_alias_calls(
                alias,
                &module_path,
                type_declarations,
                &mut members,
                skipped,
            );
        }
        if !alias.record_fields.is_empty()
            && alias.indexed_methods.iter().any(|method| {
                method
                    .params
                    .first()
                    .is_some_and(|parameter| parameter.ty.index_template().is_some())
            })
        {
            record_variants.push(RecordVariant {
                name: "empty".into(),
                object_bounds: Vec::new(),
                record_bounds: Vec::new(),
                fields: Vec::new(),
                partial: false,
                shape: Some(crate::support::js_binding_registry::BindingShape::Object(
                    Vec::new(),
                )),
            });
        }
        for field in &alias.record_getters {
            let ty = if has_discriminated || has_presence {
                record_variants::discriminated_getter_type(
                    &field.ty,
                    type_declarations,
                    &alias.type_params,
                )
            } else {
                record_variants::mapped_field_input(field, type_declarations)
            };
            let Some(ty) = ty else {
                skipped.push(DomSkippedDeclaration {
                    source: format!("{source}.{}", field.name),
                    reason: "ts_bindgen.unsupported_record_input",
                    detail: "mapped property has no checked JavaScript value representation".into(),
                });
                continue;
            };
            let property = TsPropertyDeclaration {
                name: field.name.clone(),
                computed_key: None,
                doc: None,
                readonly: true,
                optional: field.optional,
                ty,
            };
            if let Some(mut plan) = map_property(
                &alias.name,
                &alias.type_params,
                &receiver,
                &property,
                type_declarations,
                skipped,
            ) {
                plan.write_supported = false;
                members.push(DomMemberPlan::Property(plan));
            }
        }
    }
    if has_alias_operations || declaration_graph && alias.dependent_record {
        for property in &alias.projected_properties {
            let plan = map_indexed_property(
                &alias.type_params,
                &alias.type_constraints,
                property,
                type_declarations,
            )
            .or_else(|| {
                map_property(
                    &alias.name,
                    &alias.type_params,
                    &receiver,
                    property,
                    type_declarations,
                    skipped,
                )
            });
            if let Some(mut plan) = plan {
                plan.write_supported = false;
                members.push(DomMemberPlan::Property(plan));
            }
        }
    }
    for method in &alias.indexed_methods {
        match method.call_kind {
            TsCallKind::GuardedCall if recursive_host_union => {}
            _ if !has_alias_operations => continue,
            TsCallKind::GuardedCall | TsCallKind::UnionCall
                if !record_variants::recursive_unions::is_raw_generic_value(
                    &alias.ty,
                    type_declarations,
                    &alias.type_params,
                ) =>
            {
                continue;
            }
            _ => {}
        }
        if matches!(method.call_kind, TsCallKind::Index { .. }) {
            members.extend(map_index_members(&alias.name, &receiver, method, skipped));
        } else if let Some(method) = map_method(&alias.name, &receiver, method, false, skipped) {
            members.push(DomMemberPlan::Method(Box::new(method)));
        }
    }
    if members.iter().any(|member| {
        matches!(member, DomMemberPlan::Method(method) if method.call_kind == TsCallKind::GuardedCall)
    }) {
        if let TsTypeRef::Union(arms) = &alias.ty {
            for arm in arms {
                if let TsTypeRef::Primitive(kind) = arm {
                    if *kind != TsPrimitiveType::Void {
                        members.push(primitive_narrowing(*kind)?);
                    }
                }
            }
        }
    }
    if has_discriminated {
        record_narrowing::project(alias, &module_path, record_modules, &mut members);
    } else if has_exclusive_cases || open_exclusive_cases {
        named_record_unions::project_exclusive(
            alias,
            &module_path,
            type_declarations,
            &mut members,
            skipped,
        );
    } else if declaration_graph && alias_target.is_some() {
        named_record_unions::project(alias, &module_path, type_declarations, &mut members);
    }
    if indexes {
        members.extend(projected_index_members(
            &module_path,
            &alias.type_params,
            &type_constraints,
            true,
        ));
    }
    Some(DomModulePlan {
        object_type: indexed_object,
        record_parameter: indexed_object && alias.type_params.is_empty(),
        constructible: false,
        callback_mixin: false,
        record_variants,
        module_path: module_path.clone(),
        source_interface: alias.name.clone(),
        doc: alias.doc.clone(),
        type_name: type_name.clone(),
        type_params: alias.type_params.clone(),
        type_constraints,
        host_parents: Vec::new(),
        alias_target,
        source_path: format!("{source_dir}/{type_name}.terl"),
        test_path: format!("{source_dir}/{type_name}Test.terl"),
        members,
    })
}
