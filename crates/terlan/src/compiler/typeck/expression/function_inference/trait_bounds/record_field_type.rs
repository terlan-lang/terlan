use super::*;
use crate::support::js_binding_registry::RecordFieldBound;
use crate::support::record_property_projection::{conditional_property_types, ProjectionField};

pub(in super::super) fn is_projected_argument(
    scheme: &FunctionScheme,
    index: usize,
    ctx: &ExprInferContext<'_>,
    allow_shape: bool,
) -> bool {
    let parameter = &scheme.params[index];
    let empty = HashMap::new();
    scheme.bounds.iter().any(|bound| {
        if js_record_field_bound(&bound.trait_name, ctx).is_none() {
            return false;
        }
        let [Type::Var(shape), _, Type::Var(value)] = bound.trait_args.as_slice() else {
            return false;
        };
        occurs(*value, parameter, &empty) && (allow_shape || !occurs(*shape, parameter, &empty))
    })
}

fn arguments(
    bound: &FunctionBound,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<(Type, Type, Type)> {
    let [shape, key, value] = bound.trait_args.as_slice() else {
        return None;
    };
    Some((
        structural_evidence_type(shape, ctx, subst),
        structural_evidence_type(key, ctx, subst),
        structural_evidence_type(value, ctx, subst),
    ))
}

fn field_type(
    shape: &Type,
    key: &Type,
    kind: RecordFieldBound,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let value = if kind == RecordFieldBound::KeyDependent {
        field_type(shape, key, RecordFieldBound::Required, ctx, subst)
            .and_then(|value| key_dependent_value(value, ctx))
    } else {
        concrete_field_type(shape, key, kind, ctx, subst)
    };
    if let Some(value) = value {
        return Some(value);
    }

    let mut values = ctx.current_bounds.iter().filter_map(|bound| {
        if js_record_field_bound(&bound.trait_name, ctx) != Some(kind) {
            return None;
        }
        let (owner, field, value) = arguments(bound, ctx, subst)?;
        (owner == *shape && field == *key && value != Type::Dynamic).then_some(value)
    });
    let value = values.next()?;
    values.all(|other| other == value).then_some(value)
}

fn key_dependent_value(value: Type, ctx: &ExprInferContext<'_>) -> Option<Type> {
    let empty = super::record_string_key::record_keys(&value, ctx)?.is_empty();
    Some(if empty {
        normalize_union(vec![
            value,
            Type::Named {
                module: Some("std.js.Undefined".into()),
                name: "Undefined".into(),
                args: Vec::new(),
            },
        ])
    } else {
        value
    })
}

fn concrete_field_type(
    shape: &Type,
    key: &Type,
    kind: RecordFieldBound,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Type> {
    if kind == RecordFieldBound::Conditional {
        return conditional_field_type(shape, key, ctx, subst);
    }
    if let Some(key) = super::record_string_key::host_key_type(key) {
        return concrete_field_type(shape, &key, kind, ctx, subst);
    }
    if kind == RecordFieldBound::RecordProperty {
        return record_property_type(shape, key, ctx, subst);
    }
    if let Type::Union(keys) = key {
        let values = keys
            .iter()
            .map(|key| field_type(shape, key, kind, ctx, subst))
            .collect::<Option<Vec<_>>>()?;
        return Some(normalize_union(values));
    }
    if let Type::Union(shapes) = shape {
        let values = shapes
            .iter()
            .map(|shape| field_type(shape, key, kind, ctx, subst))
            .collect::<Option<Vec<_>>>()?;
        return Some(normalize_union(values));
    }
    let value = if let Some(value) = super::record_string_key::dictionary_value(shape, key, ctx) {
        value
    } else if let Type::LiteralAtom(key) = key {
        let required = kind.requires_presence();
        match shape {
            Type::Map(fields) => fields
                .iter()
                .find(|field| {
                    (!required || field.required)
                        && crate::support::js_binding_registry::record_key_matches(&field.key, key)
                })?
                .value
                .clone(),
            _ => super::record_shape_bound::declared_field(shape, key, required, ctx)
                .or_else(|| public_record_field(shape.clone(), key, ctx))?,
        }
    } else {
        return None;
    };
    let value = structural_evidence_type(&value, ctx, subst);
    let value = if kind.requires_presence() {
        value
    } else {
        let values = match value {
            Type::Union(values) => values,
            value => vec![value],
        };
        normalize_union(
            values
                .into_iter()
                .filter(|value| {
                    !matches!(value, Type::Named { module: Some(module), name, args }
                        if matches!(module.as_str(), "std.js.Undefined" | "std.js")
                            && name == "Undefined" && args.is_empty())
                })
                .collect(),
        )
    };
    (value != Type::Dynamic).then_some(value)
}

fn conditional_field_type(
    shape: &Type,
    key: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Type> {
    use crate::compiler::typeck::type_system::record_property_at::{field, projection_type};
    let Type::Tuple(keys) = key else {
        return None;
    };
    let [Type::LiteralAtom(property), required @ ..] = keys.as_slice() else {
        return None;
    };
    let required = required
        .iter()
        .map(|key| match key {
            Type::LiteralAtom(name) => Some(name.as_str()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let values = conditional_property_types(
        shape,
        property,
        &required,
        projection_type,
        |arm, key| {
            if let Some(property) = field(arm, Some(key)) {
                if !matches!(property, ProjectionField::Named { .. })
                    && !crate::commands::bind::type_projection::object_excludes_field(key)
                {
                    return None;
                }
                return Some(property);
            }
            if record_shape_bound::is_host_unknown(arm)
                || matches!(arm, Type::Named { module: Some(module), name, args }
                if args.is_empty() && matches!((module.as_str(), name.as_str()),
                    ("std.js" | "std.js.Null", "Null") | ("std.js" | "std.js.Undefined", "Undefined")))
                || matches!(arm, Type::Bool | Type::LiteralBool(_))
                    && crate::commands::bind::type_projection::boolean_excludes_field(key)
            {
                return Some(ProjectionField::Missing);
            }
            if let Some(value) = field_type(
                arm,
                &Type::LiteralAtom(key.into()),
                RecordFieldBound::Required,
                ctx,
                subst,
            ) {
                return Some(ProjectionField::Named {
                    value,
                    required: true,
                });
            }
            (crate::commands::bind::type_projection::object_excludes_field(key)
                && matches!(super::record_string_key::record_keys(arm, ctx),
                Some(super::record_string_key::RecordKeys::Finite(keys)) if !keys.contains(key)))
            .then_some(ProjectionField::Missing)
        },
    )?;
    if values.is_empty() {
        return Some(Type::Named {
            module: Some("std.js.Unknown".into()),
            name: "Unknown".into(),
            args: Vec::new(),
        });
    }
    Some(normalize_union(
        values
            .into_iter()
            .map(|value| structural_evidence_type(&value, ctx, subst))
            .collect(),
    ))
}

fn record_property_type(
    shape: &Type,
    key: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let Type::LiteralAtom(name) = key else {
        return None;
    };
    // The TypeScript conditional tests the whole indexed entry. An unknown
    // branch or an entry union cannot establish that this property is absent.
    if matches!(shape, Type::Union(_)) {
        return None;
    }
    let dictionary = |value| Type::Named {
        module: Some("std.js.Record".into()),
        name: "Record".into(),
        args: vec![value],
    };
    if let Some(value) = field_type(shape, key, RecordFieldBound::Property, ctx, subst) {
        let target = dictionary(Type::Named {
            module: Some("std.js.Unknown".into()),
            name: "Unknown".into(),
            args: Vec::new(),
        });
        return (record_shape_bound::check(&value, &target, ctx) == Some(true)).then_some(value);
    }
    record_shape_bound::declares_no_field(shape, name, ctx).then(|| dictionary(Type::Never))
}

pub(in super::super) fn refine(
    scheme: &FunctionScheme,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    call_floor: TypeVarId,
) {
    loop {
        let before = subst.len();
        for bound in &scheme.bounds {
            let Some(kind) = js_record_field_bound(&bound.trait_name, ctx) else {
                continue;
            };
            if let Some((shape, key, Type::Var(id))) = arguments(bound, ctx, subst) {
                if id >= call_floor {
                    if let Some(value) = field_type(&shape, &key, kind, ctx, subst) {
                        if !occurs(id, &value, subst) {
                            subst.insert(id, value);
                        }
                    }
                }
            }
        }
        if before == subst.len() {
            break;
        }
    }
}

pub(super) fn check(
    bound: &FunctionBound,
    kind: RecordFieldBound,
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let Some((shape, key, value)) = arguments(bound, ctx, subst) else {
        return Err(format!(
            "at `{context}` call site: invalid record field type bound"
        ));
    };
    if field_type(&shape, &key, kind, ctx, subst).as_ref() == Some(&value) {
        return Ok(());
    }
    Err(format!(
        "at `{context}` call site: expected field `{}` of {} to have type {}",
        pretty_type(&key),
        pretty_type(&shape),
        pretty_type(&value)
    ))
}

pub(super) fn check_arguments(
    bound: &FunctionBound,
    params: &[Type],
    args: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let [shape, key, value] = bound.trait_args.as_slice() else {
        return Ok(());
    };
    for (param, arg) in params.iter().zip(args) {
        let param = expand_type_aliases(param, ctx.aliases);
        let arg = structural_evidence_type(arg, ctx, subst);
        for subject in [shape, key, value] {
            if let Type::Var(subject) = subject {
                if js_record_bounds::has_unchecked_slot(&param, &arg, *subject) {
                    return Err(
                        "Dynamic cannot provide evidence for a required record field".into(),
                    );
                }
            }
        }
    }
    Ok(())
}
