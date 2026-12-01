//! Opaque recursive unions preserve JavaScript values at every nesting level.

use super::*;

pub(in crate::commands::bind) fn constructors(
    ty: &TsTypeRef,
    union_name: &str,
    declarations: &BTreeMap<String, &TsDeclaration>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<Vec<RecordVariant>> {
    let TsTypeRef::Union(arms) = ty else {
        return None;
    };
    if !ty.is_recursive_union(union_name) {
        return None;
    }

    let mut variants = Vec::new();
    let mut occupied = BTreeSet::new();
    for arm in arms {
        let variant = match arm {
            TsTypeRef::Null => Some(("from_null".into(), Vec::new(), BindingShape::Null)),
            TsTypeRef::Undefined => {
                Some(("from_undefined".into(), Vec::new(), BindingShape::Undefined))
            }
            _ => raw_value(arm, declarations, &[]).and_then(|parameter| {
                let name = variant_name(arm)?;
                let parameter_type = map_ts_type_to_terlan(&parameter).terlan_type?;
                Some((
                    name,
                    vec![DomPropertyPlan {
                        field_projection: None,
                        js_name: "value".into(),
                        terlan_name: "value".into(),
                        doc: None,
                        readonly: true,
                        write_supported: false,
                        optional: false,
                        undefined_only: false,
                        terlan_type: parameter_type,
                    }],
                    BindingShape::Argument(0),
                ))
            }),
        };
        let Some((base, fields, shape)) = variant else {
            skipped.push(DomSkippedDeclaration {
                source: union_name.into(),
                reason: "ts_bindgen.unsupported_recursive_union_arm",
                detail: format!("union arm has no checked JavaScript representation: {arm:?}"),
            });
            continue;
        };
        let mut name = base.clone();
        let mut suffix = 2;
        while !occupied.insert(name.clone()) {
            name = format!("{base}_{suffix}");
            suffix += 1;
        }
        variants.push(RecordVariant {
            name,
            object_bounds: Vec::new(),
            record_bounds: Vec::new(),
            fields,
            partial: false,
            shape: Some(shape),
        });
    }
    if variants.len() < arms.len() {
        for variant in &mut variants {
            variant.partial = true;
        }
    }
    (!variants.is_empty()).then_some(variants)
}

pub(in crate::commands::bind) fn raw_callback(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<TsTypeRef> {
    if !matches!(
        ty,
        TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. }
    ) {
        return None;
    }
    raw_value(ty, declarations, &[])
}

pub(in crate::commands::bind) fn raw_value(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
    type_parameters: &[String],
) -> Option<TsTypeRef> {
    raw_parameter(
        ty,
        declarations,
        type_parameters,
        &mut BTreeSet::new(),
        false,
    )
}

/// Checks that a value needs no conversion, including through transparent aliases.
pub(in crate::commands::bind) fn is_raw_value(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> bool {
    raw_value_preserving_aliases(ty, declarations).as_ref() == Some(ty)
}

/// Checks an unadapted JavaScript value in a generic declaration.
pub(in crate::commands::bind) fn is_raw_generic_value(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
    type_parameters: &[String],
) -> bool {
    raw_parameter(
        ty,
        declarations,
        type_parameters,
        &mut BTreeSet::new(),
        true,
    )
    .as_ref()
        == Some(ty)
}

/// Maps a host value without changing the representation of a named alias.
pub(in crate::commands::bind) fn raw_value_preserving_aliases(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<TsTypeRef> {
    raw_parameter(ty, declarations, &[], &mut BTreeSet::new(), true)
}

pub(super) fn raw_record(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<TsTypeRef> {
    let fields = ty.record_fields()?;
    if fields.is_empty() || fields.iter().any(|field| field.ty == TsTypeRef::Never) {
        return None;
    }
    let mut candidates = declarations.iter().filter_map(|(name, declaration)| {
        let TsDeclaration::TypeAlias(alias) = declaration else {
            return None;
        };
        if alias.imported || !alias.type_params.is_empty() {
            return None;
        }
        let target = alias.ty.record_fields()?;
        if target.len() != fields.len() || !target.iter().all(|field| fields.contains(field)) {
            return None;
        }
        (alias.host_record || literal_tree(&alias.ty).is_some()).then_some(name)
    });
    let name = candidates.next()?;
    candidates
        .next()
        .is_none()
        .then(|| TsTypeRef::Named(name.clone()))
}

/// Only use types whose values already have the expected host representation.
/// In particular, nested nullish values must not turn into portable `Option`s.
fn raw_parameter(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
    type_parameters: &[String],
    visiting: &mut BTreeSet<String>,
    require_identity: bool,
) -> Option<TsTypeRef> {
    use TsTypeRef::*;
    let mut raw = |ty| {
        raw_parameter(
            ty,
            declarations,
            type_parameters,
            visiting,
            require_identity,
        )
    };
    match ty {
        Primitive(primitive) if *primitive != TsPrimitiveType::Void => Some(ty.clone()),
        Never => Some(Never),
        Null | Undefined => Some(super::raw_nullish(ty)),
        BrandedPrimitive { .. } => Some(ty.clone()),
        Named(name) if name.starts_with("std.js.") || type_parameters.contains(name) => {
            Some(ty.clone())
        }
        Named(name) => match declarations.get(name)? {
            TsDeclaration::Interface(_) => Some(ty.clone()),
            TsDeclaration::TypeAlias(alias)
                if alias.type_params.is_empty()
                    && (alias.host_record
                        || literal_tree(&alias.ty).is_some()
                        || alias.ty.string_literals().is_some()
                        || alias.ty.string_templates().is_some()
                        || alias.ty.is_recursive_union(name)) =>
            {
                Some(ty.clone())
            }
            TsDeclaration::TypeAlias(alias) if visiting.insert(name.clone()) => {
                let supported = if alias.type_params.is_empty()
                    && alias.ty.record_constructor_discriminant().is_some()
                {
                    discriminated_records::constructors_with(alias, |field| {
                        raw_parameter(field, declarations, &[], visiting, require_identity)
                    })
                    .is_some()
                } else {
                    raw_parameter(&alias.ty, declarations, &[], visiting, require_identity)
                        .is_some_and(|ty| !require_identity || ty == alias.ty)
                };
                visiting.remove(name);
                supported.then(|| ty.clone())
            }
            _ => None,
        },
        Record(fields) => raw_record(ty, declarations).or_else(|| {
            // A transparent record is raw when its emitted keys and all of
            // its field representations are already the JavaScript ones.
            fields
                .iter()
                .all(|field| {
                    !field.optional
                        && field
                            .string_name()
                            .is_some_and(|name| source_name_to_terlan_identifier(name) == name)
                        && raw(&field.ty).as_ref() == Some(&field.ty)
                })
                .then(|| ty.clone())
        }),
        HostRecord(fields)
            if fields.iter().all(|field| {
                !field.optional
                    && field.string_name().is_some()
                    && raw(&field.ty).as_ref() == Some(&field.ty)
            }) =>
        {
            Some(ty.clone())
        }
        ProjectedRecord(_) => raw_record(ty, declarations),
        Array(item) => Some(Array(Box::new(raw(item)?))),
        ReadonlyArray(item) => Some(Generic {
            name: "std.js.ReadonlyArray".into(),
            args: vec![raw(item)?],
        }),
        Generic { name, args } if name == "Promise" && args.len() == 1 => Some(Generic {
            name: "std.js.Promise".into(),
            args: vec![raw(&args[0])?],
        }),
        Generic { name, args }
            if name.starts_with("std.js.")
                || matches!(declarations.get(name), Some(TsDeclaration::Interface(_)))
                || matches!(declarations.get(name), Some(TsDeclaration::TypeAlias(alias))
                    if !alias.imported && alias.dependent_record
                        && !alias.type_params.is_empty()
                        && alias.type_params.len() == args.len()
                        && map_ts_type_to_terlan(&alias.ty).terlan_type.is_none()) =>
        {
            Some(Generic {
                name: name.clone(),
                args: args.iter().map(raw).collect::<Option<_>>()?,
            })
        }
        Generic { name, args } => {
            let TsDeclaration::TypeAlias(alias) = declarations.get(name)? else {
                return None;
            };
            if alias.imported || alias.type_params.len() != args.len() {
                return None;
            }
            let arguments = args.iter().map(raw).collect::<Option<Vec<_>>>()?;
            if !visiting.insert(name.clone()) {
                return None;
            }
            let mut body = alias.ty.clone();
            crate::commands::bind::ts_parser_adapter::specialize_type_arguments(
                &mut body,
                &alias.type_params,
                &arguments,
            );
            let mut check =
                |value| raw_parameter(value, declarations, type_parameters, visiting, true);
            let direct = match &body {
                Tuple(elements) | ReadonlyTuple(elements)
                    if elements.iter().filter(|element| element.rest).count() == 1
                        && alias
                            .type_constraints
                            .iter()
                            .flatten()
                            .all(|constraint| *constraint == TsTypeRef::CallableBound) =>
                {
                    elements.iter().all(|element| {
                        !element.optional
                            && (!element.rest || matches!(element.ty, Array(_)))
                            && check(&element.ty).as_ref() == Some(&element.ty)
                    })
                }
                _ => check(&body).as_ref() == Some(&body),
            };
            visiting.remove(name);
            direct.then(|| Generic {
                name: name.clone(),
                args: arguments,
            })
        }
        Callback {
            params,
            return_type,
        }
        | MethodCallback {
            params,
            return_type,
        } => {
            let params = params.iter().map(&mut raw).collect::<Option<_>>()?;
            let return_type = if **return_type == Primitive(TsPrimitiveType::Void) {
                Primitive(TsPrimitiveType::Void)
            } else {
                raw(return_type)?
            };
            let return_type = Box::new(return_type);
            Some(if matches!(ty, MethodCallback { .. }) {
                MethodCallback {
                    params,
                    return_type,
                }
            } else {
                Callback {
                    params,
                    return_type,
                }
            })
        }
        Union(arms) => Some(Union(arms.iter().map(raw).collect::<Option<_>>()?)),
        Intersection(parts)
            if map_ts_type_to_terlan(ty).terlan_type.is_some()
                && parts.iter().all(|part| raw(part).as_ref() == Some(part)) =>
        {
            Some(ty.clone())
        }
        _ => None,
    }
}

fn variant_name(ty: &TsTypeRef) -> Option<String> {
    let name = match ty {
        TsTypeRef::Primitive(TsPrimitiveType::String) => "string",
        TsTypeRef::Primitive(TsPrimitiveType::Number) => "number",
        TsTypeRef::Primitive(TsPrimitiveType::Boolean) => "boolean",
        TsTypeRef::Primitive(TsPrimitiveType::BigInt) => "big_int",
        TsTypeRef::Named(name)
        | TsTypeRef::Generic { name, .. }
        | TsTypeRef::BrandedPrimitive { name, .. } => name.rsplit('.').next()?,
        TsTypeRef::Array(_) => "array",
        TsTypeRef::ReadonlyArray(_) => "readonly_array",
        TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. } => "callback",
        _ => return None,
    };
    Some(source_name_to_terlan_identifier(&format!("from_{name}")))
}
