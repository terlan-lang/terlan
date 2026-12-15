//! Resolve structural evidence against the declaring module of each field.

use super::*;

/// Validates a concrete closed struct or typed map against a required shape.
pub(super) fn check_concrete_structural_shape(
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
pub(super) fn structural_field_type_satisfies(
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
