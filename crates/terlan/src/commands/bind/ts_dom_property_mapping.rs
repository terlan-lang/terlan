use super::*;

/// Returns the Terlan namespace used for one TypeScript binding.
///
/// Inputs:
/// - `namespace`: manifest-provided namespace, or an empty namespace for older
///   parser-only tests and fixtures.
///
/// Output:
/// - Namespace used to construct generated module paths and output paths.
///
/// Transformation:
/// - Preserves explicit manifest namespaces and falls back to the original DOM
///   namespace for direct parser fixtures that bypass the input manifest.
pub(in crate::commands::bind) fn binding_namespace(namespace: &str) -> &str {
    if namespace.is_empty() {
        "std.js.Dom"
    } else {
        namespace
    }
}

/// Converts a Terlan namespace into a generated source directory.
///
/// Inputs:
/// - `namespace`: manifest-owned module namespace such as `std.js.Dom`.
///
/// Output:
/// - Repository-relative directory path.
///
/// Transformation:
/// - Maps dotted module namespace segments to the checked-in stdlib directory
///   layout used by generated TypeScript bindings.
pub(in crate::commands::bind) fn namespace_to_source_dir(namespace: &str) -> String {
    namespace
        .split('.')
        .map(source_name_to_terlan_identifier)
        .collect::<Vec<_>>()
        .join("/")
}

/// Converts a parser-level unsupported member into a DOM skip row.
///
/// Inputs:
/// - `interface_name`: source TypeScript interface name.
/// - `unsupported`: parser adapter skip metadata.
///
/// Output:
/// - DOM-level skipped declaration row.
///
/// Transformation:
/// - Prefixes the member source with the interface name so generated skip
///   manifests explain every absent TypeScript member by source path.
pub(in crate::commands::bind) fn map_unsupported_member(
    source: String,
    unsupported: &TsUnsupportedMember,
) -> DomSkippedDeclaration {
    DomSkippedDeclaration {
        source,
        reason: unsupported.reason,
        detail: unsupported.detail.clone(),
    }
}

/// Returns a unique skip-manifest source for an unsupported interface member.
pub(in crate::commands::bind) fn unique_unsupported_member_source(
    interface_name: &str,
    unsupported: &TsUnsupportedMember,
    seen: &mut BTreeMap<String, usize>,
) -> String {
    let base = format!("{interface_name}.{}", unsupported.source);
    let count = seen.entry(base.clone()).or_insert(0);
    *count += 1;
    if *count == 1 {
        base
    } else {
        format!("{base}#{}", *count)
    }
}

/// Maps one TypeScript property into a DOM property plan.
///
/// Inputs:
/// - `interface_name`: source interface name for diagnostics.
/// - `property`: neutral property declaration.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `Some(DomPropertyPlan)` when the property type maps successfully.
/// - `None` when mapping is skipped with diagnostics.
///
/// Transformation:
/// - Converts the TypeScript type and derives a Terlan `snake_case` member
///   name while preserving the original JavaScript name.
pub(in crate::commands::bind) fn map_property(
    interface_name: &str,
    type_params: &[String],
    this_type: &TsTypeRef,
    property: &TsPropertyDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomPropertyPlan> {
    let mut ty =
        crate::commands::bind::ts_parser_adapter::specialize_this_type(&property.ty, this_type);
    let has_inference_markers = project_property_result(&mut ty);
    let key_shape = string_key_object(&ty, declarations)
        .filter(|shape| matches!(shape, TsTypeRef::Named(name) if type_params.contains(name)))
        .cloned();
    let open_key = key_shape.is_some();
    if let Some(shape) = key_shape {
        ty = TsTypeRef::Generic {
            name: "std.js.StringKeys".into(),
            args: vec![shape],
        };
    }
    if let Some(shape) = crate::commands::bind::ts_parser_adapter::readonly_object(&ty).filter(|shape| {
        shape.record_fields().is_some()
            || matches!(shape, TsTypeRef::Named(name)
                if declarations.get(name).and_then(|record| record_shapes::closed_record(record)).is_some())
    }) {
        ty = TsTypeRef::Generic {
            name: "std.js.ReadonlyRecord".into(),
            args: vec![raw_readonly_shape(shape)],
        };
    }
    project_readonly_literal_arrays(&mut ty, declarations);
    let mapping = map_ts_result_to_terlan(&ty);
    let mut terlan_type = mapped_type_or_skip(
        format!("{interface_name}.{}", property.name),
        mapping,
        skipped,
    )?;
    if property.optional && !terlan_type.starts_with("Option[") {
        terlan_type = format!("Option[{terlan_type}]");
    }

    Some(DomPropertyPlan {
        field_projection: None,
        write_supported: !has_inference_markers
            && ((open_key && !property.optional) || writable_type(&ty, type_params)),
        js_name: property.name.clone(),
        terlan_name: source_name_to_terlan_identifier(&property.name),
        doc: property.doc.clone(),
        readonly: property.readonly,
        optional: property.optional,
        undefined_only: undefined_only(&ty, property.optional),
        terlan_type,
    })
}

/// A readonly view reads the original JS properties, including undefined and
/// null, before applying any result adapter.
pub(in crate::commands::bind) fn raw_readonly_shape(ty: &TsTypeRef) -> TsTypeRef {
    match ty {
        TsTypeRef::Record(fields)
        | TsTypeRef::ProjectedRecord(fields)
        | TsTypeRef::HostRecord(fields) => TsTypeRef::HostRecord(
            fields
                .iter()
                .cloned()
                .map(|mut field| {
                    field.ty = raw_readonly_shape(&field.ty);
                    if field.optional {
                        let mut alternatives = match field.ty {
                            TsTypeRef::Union(types) => types,
                            ty => vec![ty],
                        };
                        alternatives.push(TsTypeRef::Named("std.js.Undefined".into()));
                        field.ty = TsTypeRef::Union(alternatives);
                        field.optional = false;
                    }
                    field
                })
                .collect(),
        ),
        TsTypeRef::Union(arms) => TsTypeRef::Union(arms.iter().map(raw_readonly_shape).collect()),
        TsTypeRef::Undefined => TsTypeRef::Named("std.js.Undefined".into()),
        TsTypeRef::Null => TsTypeRef::Named("std.js.Null".into()),
        other => other.clone(),
    }
}

pub(in crate::commands::bind) fn map_indexed_property(
    type_params: &[String],
    type_constraints: &[Option<TsTypeRef>],
    property: &TsPropertyDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomPropertyPlan> {
    let readonly_target = crate::commands::bind::ts_parser_adapter::readonly_object(&property.ty);
    let mut type_bounds = Vec::new();
    let mut write_supported = false;
    let indexed = readonly_target.unwrap_or(&property.ty);
    let key_dependent =
        if let (None, TsTypeRef::Conditional(condition)) = (readonly_target, indexed) {
            let object = condition.empty_key_object()?;
            let TsTypeRef::Union(then_values) = &condition.then_type else {
                return None;
            };
            (&condition.else_type == object
                && then_values.len() == 2
                && then_values.contains(object)
                && then_values.contains(&TsTypeRef::Undefined))
            .then_some(object)
        } else {
            None
        };
    let mut fields = Vec::new();
    let mut terlan_type = if let Some(TsTypeRef::Named(shape)) = readonly_target {
        type_bounds = readonly_type_bounds(shape, type_params, type_constraints)?;
        format!("std.js.ReadonlyRecord[{shape}]")
    } else if readonly_target.is_some() || key_dependent.is_some() {
        let mut field = field_projection(
            type_params,
            type_constraints,
            key_dependent.unwrap_or(indexed),
            declarations,
        )?;
        if key_dependent.is_some() {
            field.kind = RecordFieldBound::KeyDependent;
        }
        let value = field.value.clone();
        fields.push(field);
        if readonly_target.is_some() {
            format!("std.js.ReadonlyRecord[{value}]")
        } else {
            value
        }
    } else {
        let projected = replace_indexed_property_fields(
            type_params,
            type_constraints,
            indexed,
            declarations,
            &mut fields,
        )?;
        if fields.is_empty() {
            return None;
        }
        for (name, bound) in type_params.iter().zip(type_constraints) {
            if let Some(bound) = bound {
                if !fields.iter().any(|field| field.shape == *name) {
                    type_bounds.push((name.clone(), mapped_record_bound(bound, declarations)?));
                }
            }
        }
        if !property.readonly {
            let parameters = type_params
                .iter()
                .cloned()
                .chain(fields.iter().map(|field| field.value.clone()))
                .collect::<Vec<_>>();
            write_supported = record_variants::recursive_unions::is_raw_generic_value(
                &projected,
                declarations,
                &parameters,
            );
        }
        map_ts_result_to_terlan(&projected).terlan_type?
    };
    if property.optional && !terlan_type.starts_with("Option[") {
        terlan_type = format!("Option[{terlan_type}]");
    }
    Some(DomPropertyPlan {
        terlan_type,
        field_projection: Some(PropertyProjection {
            fields,
            type_bounds,
        }),
        write_supported,
        js_name: property.name.clone(),
        terlan_name: source_name_to_terlan_identifier(&property.name),
        doc: property.doc.clone(),
        readonly: property.readonly,
        optional: property.optional,
        undefined_only: undefined_only(&property.ty, property.optional),
    })
}

pub(in crate::commands::bind) fn readonly_type_bounds(
    shape: &str,
    type_params: &[String],
    type_constraints: &[Option<TsTypeRef>],
) -> Option<Vec<(String, String)>> {
    fn object_bound(bound: &TsTypeRef) -> bool {
        matches!(bound, TsTypeRef::Object | TsTypeRef::ObjectBound)
            || matches!(bound, TsTypeRef::Named(name) if name == "std.js.Object")
    }
    let position = type_params.iter().position(|param| param == shape)?;
    if !object_bound(type_constraints.get(position)?.as_ref()?) {
        return None;
    }
    type_params
        .iter()
        .zip(type_constraints)
        .filter_map(|(name, bound)| Some((name, bound.as_ref()?)))
        .map(|(name, bound)| {
            let bound = if object_bound(bound) {
                "std.js.Object".into()
            } else {
                map_ts_type_to_terlan(bound).terlan_type?
            };
            Some((name.clone(), bound))
        })
        .collect()
}

pub(in crate::commands::bind) fn replace_indexed_property_fields(
    type_params: &[String],
    type_constraints: &[Option<TsTypeRef>],
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
    fields: &mut Vec<FieldProjection>,
) -> Option<TsTypeRef> {
    rewrite_indexed_types(ty, &mut |indexed| {
        let field = resolve_indexed_field(type_params, type_constraints, indexed, declarations)?;
        Some(push_field_projection(field, fields))
    })
}

pub(in crate::commands::bind) fn rewrite_indexed_types(
    ty: &TsTypeRef,
    resolve: &mut impl FnMut(&TsTypeRef) -> Option<String>,
) -> Option<TsTypeRef> {
    Some(match ty {
        TsTypeRef::Indexed { .. } => TsTypeRef::Named(resolve(ty)?),
        TsTypeRef::Generic { name, args } => TsTypeRef::Generic {
            name: name.clone(),
            args: args
                .iter()
                .map(|arg| rewrite_indexed_types(arg, resolve))
                .collect::<Option<_>>()?,
        },
        TsTypeRef::Union(arms) => TsTypeRef::Union(
            arms.iter()
                .map(|arm| rewrite_indexed_types(arm, resolve))
                .collect::<Option<_>>()?,
        ),
        TsTypeRef::Array(value) => {
            TsTypeRef::Array(Box::new(rewrite_indexed_types(value, resolve)?))
        }
        TsTypeRef::ReadonlyArray(value) => TsTypeRef::Generic {
            name: "std.js.ReadonlyArray".into(),
            args: vec![rewrite_indexed_types(value, resolve)?],
        },
        value => value.clone(),
    })
}

pub(in crate::commands::bind) fn field_projection(
    type_params: &[String],
    type_constraints: &[Option<TsTypeRef>],
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<FieldProjection> {
    let projection = resolve_indexed_field(type_params, type_constraints, ty, declarations)?;
    let other_bound = type_params
        .iter()
        .zip(type_constraints)
        .any(|(name, constraint)| name != &projection.shape && constraint.is_some());
    (!other_bound).then_some(projection)
}

pub(in crate::commands::bind) fn resolve_indexed_field(
    type_params: &[String],
    type_constraints: &[Option<TsTypeRef>],
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<FieldProjection> {
    let TsTypeRef::Indexed { object, index } = ty else {
        return None;
    };
    let (TsTypeRef::Named(shape), TsTypeRef::StringLiteral(key)) =
        (object.as_ref(), index.as_ref())
    else {
        return None;
    };
    let position = type_params.iter().position(|param| param == shape)?;
    let constraint = type_constraints.get(position)?.as_ref()?;
    let fields = record_bound_fields(constraint, declarations)?;
    let bound_field = fields
        .iter()
        .find(|field| !field.optional && field.string_name() == Some(key))?;
    if !is_raw_host_value(&bound_field.ty, declarations) {
        return None;
    }
    let shape_bound = map_ts_type_to_terlan(&TsTypeRef::Record(fields)).terlan_type?;
    let mut value = "TFieldValue".to_owned();
    while type_params.contains(&value) {
        value.push('_');
    }
    Some(FieldProjection {
        kind: RecordFieldBound::Required,
        shape: shape.clone(),
        shape_bound: Some(shape_bound),
        key: FieldKey::Literal(key.clone()),
        value,
    })
}

pub(in crate::commands::bind) fn record_bound_fields(
    constraint: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<Vec<TsRecordField>> {
    let mut fields = match constraint {
        TsTypeRef::Record(fields) => fields.clone(),
        TsTypeRef::Named(name) => {
            let TsDeclaration::Interface(bound) = declarations.get(name)? else {
                return None;
            };
            if !bound.structural_record
                || !bound.parents.is_empty()
                || !bound.type_params.is_empty()
            {
                return None;
            }
            bound
                .members
                .iter()
                .map(|member| {
                    let TsInterfaceMember::Property(property) = member else {
                        return None;
                    };
                    property.computed_key.is_none().then(|| TsRecordField {
                        name: property.name.clone(),
                        private_symbol: false,
                        optional: property.optional,
                        readonly: property.readonly,
                        ty: property.ty.clone(),
                    })
                })
                .collect::<Option<Vec<_>>>()?
        }
        _ => return None,
    };
    for field in &mut fields {
        let host = match field.ty {
            TsTypeRef::Object => "std.js.Object",
            TsTypeRef::Unknown => "std.js.Unknown",
            _ => continue,
        };
        field.ty = TsTypeRef::Named(host.into());
    }
    Some(fields)
}

pub(in crate::commands::bind) fn mapped_record_bound(
    bound: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<String> {
    let fields = record_bound_fields(bound, declarations)?;
    map_ts_type_to_terlan(&TsTypeRef::Record(fields)).terlan_type
}

pub(in crate::commands::bind) fn map_indexed_method(
    interface: &TsInterfaceDeclaration,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMethodPlan> {
    if method.call_kind != TsCallKind::Method || !method.type_params.is_empty() {
        return None;
    }
    let mut method = method.clone();
    let single_parameter = method.params.len() == 1;
    let mut projections = Vec::new();
    let mut string_key_bounds = Vec::<[String; 2]>::new();
    let mut supplied_key_name = None;
    for parameter in &mut method.params {
        if let Some(object) = string_key_object(&parameter.ty, declarations) {
            if parameter.rest || (parameter.optional && !single_parameter) {
                return None;
            }
            let shape = project_indexed_type(interface, object, declarations, &mut projections)?;
            let mut key = "TRecordKey".to_owned();
            while interface.type_params.contains(&key)
                || string_key_bounds
                    .iter()
                    .any(|[_, existing]| existing == &key)
            {
                key.push('_');
            }
            string_key_bounds.push([shape, key.clone()]);
            parameter.ty = TsTypeRef::Named(key);
            if parameter.optional {
                supplied_key_name = Some(source_name_to_terlan_identifier(&parameter.name));
                parameter.optional = false;
            }
        } else if matches!(parameter.ty, TsTypeRef::Indexed { .. }) {
            let value =
                project_indexed_type(interface, &parameter.ty, declarations, &mut projections)?;
            parameter.ty = TsTypeRef::Named(value);
        }
    }
    if matches!(method.return_type, TsTypeRef::Indexed { .. }) {
        let value = project_indexed_type(
            interface,
            &method.return_type,
            declarations,
            &mut projections,
        )?;
        method.return_type = TsTypeRef::Named(value);
    }
    let first = projections.first()?;
    let mut plan = map_method(&interface.name, this_type, &method, false, &mut Vec::new())?;
    if let Some(key) = supplied_key_name {
        plan.terlan_name = format!("{}_{key}", plan.terlan_name);
    }
    plan.type_params.push(first.shape.clone());
    plan.type_constraints.push(first.shape_bound.clone());
    for projection in &projections {
        plan.type_params.push(projection.value.clone());
        plan.type_constraints.push(None);
    }
    plan.field_projections = projections;
    for [_, key] in &string_key_bounds {
        plan.type_params.push(key.clone());
        plan.type_constraints.push(None);
    }
    plan.string_key_bounds = string_key_bounds;
    Some(plan)
}

pub(in crate::commands::bind) fn map_closed_indexed_method(
    interface: &TsInterfaceDeclaration,
    receiver: &TsTypeRef,
    method: &TsMethodDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMethodPlan> {
    if method.optional || method.explicit_this || method.type_defaults.iter().any(Option::is_some) {
        return None;
    }
    let TsTypeRef::Named(shape) =
        crate::commands::bind::ts_parser_adapter::indexed_lookup_object(method)?
    else {
        return None;
    };
    let mut overloads = interface.members.iter().filter(|member| {
        matches!(member, TsInterfaceMember::Method(other)
            if other.name == method.name && other.fixed_key.is_none())
    });
    if overloads.nth(1).is_some() {
        return None;
    }
    let declaration = declarations.get(shape)?;
    let fields = record_shapes::closed_record(declaration)?;
    if fields.is_empty() || fields.iter().any(|field| !field.required) {
        return None;
    }
    let raw = |value: &TsTypeRef| is_raw_host_value(value, declarations);
    let all_raw = match declaration {
        TsDeclaration::Interface(record) => record.members.iter().all(
            |member| matches!(member, TsInterfaceMember::Property(property) if raw(&property.ty)),
        ),
        TsDeclaration::TypeAlias(record) => record
            .ty
            .record_fields()?
            .iter()
            .all(|field| raw(&field.ty)),
        _ => false,
    };
    if !all_raw {
        return None;
    }
    let key = method.type_params.first()?.clone();
    let value = record_narrowing::fresh_name("TFieldValue", |name| {
        name != key
            && !interface
                .type_params
                .iter()
                .any(|parameter| parameter == name)
    });
    let mut signature = method.clone();
    signature.type_constraints[0] = None;
    signature.type_params.push(value.clone());
    signature.type_constraints.push(None);
    signature.type_defaults.push(None);
    signature.return_type = TsTypeRef::Named(value.clone());
    let mut plan = map_method(
        &interface.name,
        receiver,
        &signature,
        false,
        &mut Vec::new(),
    )?;
    plan.field_projections.push(FieldProjection {
        kind: RecordFieldBound::Required,
        shape: shape.clone(),
        shape_bound: None,
        key: FieldKey::Parameter(key.clone()),
        value,
    });
    plan.string_key_bounds.push([shape.clone(), key]);
    Some(plan)
}

pub(in crate::commands::bind) fn project_indexed_type(
    interface: &TsInterfaceDeclaration,
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
    projections: &mut Vec<FieldProjection>,
) -> Option<String> {
    let projection = field_projection(
        &interface.type_params,
        &interface.type_constraints,
        ty,
        declarations,
    )?;
    Some(push_field_projection(projection, projections))
}

pub(in crate::commands::bind) fn push_field_projection(
    mut projection: FieldProjection,
    projections: &mut Vec<FieldProjection>,
) -> String {
    if let Some(existing) = projections
        .iter()
        .find(|existing| existing.shape == projection.shape && existing.key == projection.key)
    {
        return existing.value.clone();
    }
    while projections
        .iter()
        .any(|existing| existing.value == projection.value)
    {
        projection.value.push('_');
    }
    let value = projection.value.clone();
    projections.push(projection);
    value
}

pub(in crate::commands::bind) fn string_key_object<'a>(
    ty: &'a TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<&'a TsTypeRef> {
    if let Some(object) = direct_string_key_object(ty) {
        return Some(object);
    }
    let TsTypeRef::Generic { name, args } = ty else {
        return None;
    };
    let TsDeclaration::TypeAlias(alias) = declarations.get(name)? else {
        return None;
    };
    let [argument] = args.as_slice() else {
        return None;
    };
    let [parameter] = alias.type_params.as_slice() else {
        return None;
    };
    if !matches!(
        alias.type_constraints.as_slice(),
        [None | Some(TsTypeRef::Object | TsTypeRef::ObjectBound)]
    ) && !matches!(alias.type_constraints.as_slice(), [Some(TsTypeRef::Named(name))] if name == "std.js.Object")
    {
        return None;
    }
    matches!(direct_string_key_object(&alias.ty), Some(TsTypeRef::Named(name)) if name == parameter)
        .then_some(argument)
}

pub(in crate::commands::bind) fn direct_string_key_object(ty: &TsTypeRef) -> Option<&TsTypeRef> {
    match ty {
        TsTypeRef::StringKeys(object) => Some(object),
        TsTypeRef::Generic { name, args } if name == "Extract" => match args.as_slice() {
            [TsTypeRef::KeyOf(object), TsTypeRef::Primitive(TsPrimitiveType::String)] => {
                Some(object)
            }
            _ => None,
        },
        _ => None,
    }
}
// A getter obtains the type arguments from its receiver. The input marker
// still belongs to the original declaration when planning a constructor.
pub(in crate::commands::bind) fn project_property_result(ty: &mut TsTypeRef) -> bool {
    let mut changed = false;
    while let TsTypeRef::NoInfer(value) = ty {
        *ty = value.as_ref().clone();
        changed = true;
    }
    ty.for_each_child_mut(|child| changed |= project_property_result(child));
    changed
}

/// Map readonly arrays of declared string literals for property access while
/// leaving the source type available to record constructor planning.
pub(in crate::commands::bind) fn project_readonly_literal_arrays(
    ty: &mut TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) {
    if let TsTypeRef::Union(arms) = ty {
        for arm in arms {
            project_readonly_literal_arrays(arm, declarations);
        }
    } else if let TsTypeRef::ReadonlyArray(item) = ty {
        if matches!(item.as_ref(), TsTypeRef::Named(name)
            if matches!(declarations.get(name), Some(TsDeclaration::TypeAlias(alias))
                if alias.type_params.is_empty() && alias.ty.string_literals().is_some()))
        {
            *ty = TsTypeRef::Generic {
                name: "std.js.ReadonlyArray".into(),
                args: vec![item.as_ref().clone()],
            };
        }
    }
}
