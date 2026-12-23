//! Resolve structural evidence against the declaring module of each field.

use super::*;

/// Validates a concrete closed struct or typed map against a required shape.
fn check_concrete_structural_shape(
    subject: &Type,
    required_fields: &[MapFieldType],
    context: &str,
    ctx: &ExprInferContext<'_>,
) -> Result<(), String> {
    match subject {
        Type::Named { module, name, .. } => {
            // A public field can carry a qualified type whose short name was
            // never imported, or names a different struct in this module.
            // Use the same owner as public_record_field for both checks.
            let owner = module.as_deref().filter(|m| *m != ctx.current_module);
            let exported = owner
                .and_then(|module| ctx.interface_map.get(module))
                .and_then(|interface| interface.struct_fields.get(name));
            let local = ctx.struct_fields.get(name);
            if exported.is_none() && (owner.is_some() || local.is_none()) {
                return Err(format!(
                    "unproven_implication: `{context}` requires closed structural evidence for {}, but the type has no visible struct shape",
                    pretty_type(subject)
                ));
            }
            for required in required_fields {
                let visibility = if let Some(fields) = exported {
                    fields
                        .iter()
                        .find(|field| field.name == required.key)
                        .map(|field| field.is_private)
                } else {
                    local.and_then(|fields| fields.get(&required.key)).map(|_| {
                        ctx.struct_field_visibility
                            .get(name)
                            .and_then(|fields| fields.get(&required.key))
                            .is_some_and(|field| field.is_private)
                    })
                };
                let Some(is_private) = visibility else {
                    return Err(format!(
                        "unproven_implication: `{context}` requires field `{}` on {}",
                        required.key,
                        pretty_type(subject)
                    ));
                };
                if is_private {
                    return Err(format!(
                        "unproven_implication: `{context}` cannot use private field `{}` as structural evidence for {}",
                        required.key,
                        pretty_type(subject)
                    ));
                }
                let actual =
                    public_record_field(subject.clone(), &required.key, ctx).ok_or_else(|| {
                        format!(
                            "unproven_implication: `{context}` requires public field `{}` on {}",
                            required.key,
                            pretty_type(subject)
                        )
                    })?;
                structural_field_type_satisfies(&actual, subject, required, context, ctx)?;
            }
            Ok(())
        }
        Type::Map(available) if !available.is_empty() => {
            for required in required_fields {
                let Some(actual) = available.iter().find(|field| {
                    field.key == required.key && (!required.required || field.required)
                }) else {
                    return Err(format!(
                        "unproven_implication: `{context}` requires field `{}` on {}",
                        required.key,
                        pretty_type(subject)
                    ));
                };
                structural_field_type_satisfies(&actual.value, subject, required, context, ctx)?;
            }
            Ok(())
        }
        _ => Err(format!(
            "unproven_implication: `{context}` requires closed structural evidence, found {}",
            pretty_type(subject)
        )),
    }
}

/// Checks one concrete field type, recursively validating nested shapes.
fn structural_field_type_satisfies(
    actual: &Type,
    subject: &Type,
    field: &MapFieldType,
    context: &str,
    ctx: &ExprInferContext<'_>,
) -> Result<(), String> {
    let required = &field.value;
    if let Type::Map(required_fields) = required {
        return check_concrete_structural_shape(actual, required_fields, context, ctx);
    }

    let actual = expand_type_aliases(actual, ctx.aliases);
    let required = expand_type_aliases(required, ctx.aliases);
    if is_subtype_with_aliases(&actual, &required, ctx.aliases)
        || (required == Type::Binary && js_record_bounds::has_string_identity(&actual, ctx))
        || (record_shape_bound::is_host_unknown(&required)
            && record_payload::raw_value(&actual, ctx))
        || (matches!(&required, Type::Named { module: Some(module), name, args }
            if module == "std.js.Object" && name == "Object" && args.is_empty())
            && has_js_shape_evidence(&actual, JsShapeBound::ObjectLike, ctx, &HashMap::new()))
    {
        Ok(())
    } else {
        Err(format!(
            "unproven_implication: `{context}` requires field `{}` on {} to have type {}, found {}",
            field.key,
            pretty_type(subject),
            pretty_type(&required),
            pretty_type(&actual)
        ))
    }
}

/// Validates one instantiated structural implication at a declaration or call
/// boundary.
pub(super) fn check_structural_implication_bound(
    args: &[Type],
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let [subject, target] = args else {
        return Err(format!(
            "unproven_implication: malformed structural evidence at `{context}`"
        ));
    };
    let Type::Map(required_fields) = target else {
        return check_named_implication_bound(subject, target, context, ctx, subst);
    };

    if matches!(subject, Type::Var(_)) {
        let entailed = ctx.current_bounds.iter().any(|bound| {
            let [candidate_subject, Type::Map(candidate_fields)] = bound.trait_args.as_slice()
            else {
                return false;
            };
            bound.trait_name == STRUCTURAL_IMPLICATION_BOUND
                && structural_evidence_type(candidate_subject, ctx, subst) == *subject
                && structural_fields_entail(subject, candidate_fields, required_fields, ctx, subst)
        });
        return entailed.then_some(()).ok_or_else(|| {
            format!(
                "unproven_implication: `{context}` requires {} => {}",
                pretty_type(subject),
                pretty_type(&Type::Map(required_fields.clone()))
            )
        });
    }

    check_concrete_structural_shape(subject, required_fields, context, ctx)
}

fn check_named_implication_bound(
    subject: &Type,
    target: &Type,
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let proved = matches!(target, Type::Named { .. } | Type::Binary)
        && if matches!(subject, Type::Var(_)) {
            ctx.current_bounds.iter().any(|bound| {
                let [candidate_subject, candidate_target] = bound.trait_args.as_slice() else {
                    return false;
                };
                bound.trait_name == STRUCTURAL_IMPLICATION_BOUND
                    && structural_evidence_type(candidate_subject, ctx, subst) == *subject
                    && proves_named_bound(
                        &structural_evidence_type(candidate_target, ctx, subst),
                        target,
                        ctx,
                    )
            })
        } else {
            proves_named_bound(subject, target, ctx)
        };
    proved.then_some(()).ok_or_else(|| {
        format!(
            "unproven_implication: `{context}` requires {} => {}",
            pretty_type(subject),
            pretty_type(target)
        )
    })
}

pub(super) fn proves_named_bound(actual: &Type, target: &Type, ctx: &ExprInferContext<'_>) -> bool {
    proves_named_bound_inner(actual, target, ctx, &mut HashSet::new())
}

fn proves_named_bound_inner(
    actual: &Type,
    target: &Type,
    ctx: &ExprInferContext<'_>,
    ancestry: &mut HashSet<Type>,
) -> bool {
    if let Type::Named {
        module: Some(module),
        name,
        args,
    } = target
    {
        if crate::terlan_hir::public_type_path(module, name)
            == crate::support::js_binding_registry::TYPESCRIPT_ARGUMENT
        {
            return actual == target
                || crate::commands::bind::type_projection::proves_argument(actual, args);
        }
        if crate::terlan_hir::public_type_path(module, name)
            == crate::support::js_binding_registry::FUNCTION_OR_CONSTRUCTOR
            && args.is_empty()
        {
            return actual == target || crate::compiler::typeck::type_system::constructor_projection::is_function_or_constructor(actual);
        }
        if matches!(module.as_str(), "std.js" | "std.js.StringKeys") && name == "StringKeys" {
            if let [record] = args.as_slice() {
                return *actual == Type::Never
                    || record_string_key::contains_key(record, actual, ctx);
            }
        }
    }
    if *target == Type::Binary {
        return *actual == Type::Never || js_record_bounds::has_string_identity(actual, ctx);
    }
    if matches!(target, Type::Named { module: Some(module), name, args }
        if matches!(module.as_str(), "std.js.Object" | "std.js") && name == "Object" && args.is_empty())
        && has_js_shape_evidence(actual, JsShapeBound::ObjectLike, ctx, &HashMap::new())
    {
        return true;
    }
    if let Some(proved) = record_shape_bound::check(actual, target, ctx) {
        return proved;
    }
    match actual {
        Type::Named { module, name, args } => {
            if is_subtype_with_aliases(actual, target, ctx.aliases) {
                return true;
            }
            let owner = crate::terlan_hir::public_type_path(
                module.as_deref().unwrap_or(ctx.current_module),
                name,
            );
            let Some(heritage) = crate::support::js_binding_registry::typescript_heritage(&owner)
            else {
                return false;
            };
            if heritage.parameters.len() != args.len()
                || ancestry.len() >= 64
                || !ancestry.insert(actual.clone())
            {
                return false;
            }
            let first_var = args
                .iter()
                .filter_map(max_type_var)
                .max()
                .map_or(0, |id| id + 1);
            let vars: HashMap<_, _> = heritage
                .parameters
                .iter()
                .cloned()
                .zip(first_var..)
                .collect();
            let substitutions: HashMap<_, _> = (first_var..).zip(args.iter().cloned()).collect();
            let next_declared_var = first_var + args.len();
            let proved = heritage.parents.iter().any(|parent| {
                let mut vars = vars.clone();
                let mut next_var = next_declared_var;
                let Some(parent) =
                    parse_type_expr(parent, &HashSet::new(), &mut vars, &mut next_var)
                else {
                    return false;
                };
                if next_var != next_declared_var {
                    return false;
                }
                let parent = structural_evidence_type(&parent, ctx, &substitutions);
                proves_named_bound_inner(&parent, target, ctx, ancestry)
            });
            ancestry.remove(actual);
            proved
        }
        Type::Union(arms) => {
            !arms.is_empty()
                && arms
                    .iter()
                    .all(|arm| proves_named_bound_inner(arm, target, ctx, ancestry))
        }
        Type::Never => true,
        _ => false,
    }
}

/// Checks whether one evidence shape includes every field required by another.
fn structural_fields_entail(
    subject: &Type,
    available: &[MapFieldType],
    required: &[MapFieldType],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    required.iter().all(|required_field| {
        available
            .iter()
            .find(|field| {
                field.key == required_field.key && (!required_field.required || field.required)
            })
            .is_some_and(|available_field| {
                structural_field_type_satisfies(
                    &structural_evidence_type(&available_field.value, ctx, subst),
                    subject,
                    required_field,
                    "structural evidence",
                    ctx,
                )
                .is_ok()
            })
    })
}
