use super::*;
pub(super) use crate::support::js_binding_registry::RecordKeys;
use std::collections::BTreeSet;

pub(crate) fn is_key_argument(
    scheme: &FunctionScheme,
    parameter: &Type,
    ctx: &ExprInferContext<'_>,
) -> bool {
    scheme.bounds.iter().any(|bound| {
        is_js_record_string_key_bound(&bound.trait_name, ctx)
            && matches!(bound.trait_args.as_slice(), [_, key] if key == parameter)
    })
}

/// Converts a JavaScript literal type to the key evidence used for record fields.
pub(super) fn host_key_type(key: &Type) -> Option<Type> {
    if let Some(key) = crate::terlan_typeck::type_system::js_string_literal(key) {
        return Some(Type::LiteralAtom(key.into()));
    }
    let Type::Named {
        module: Some(module),
        name,
        args,
    } = key
    else {
        return None;
    };
    if !args.is_empty() {
        return None;
    }
    let path = crate::terlan_hir::public_type_path(module, name);
    let domain = crate::support::js_binding_registry::string_literal_domain(&path)?;
    if domain.is_empty() {
        return None;
    }
    Some(normalize_union(
        domain.iter().cloned().map(Type::LiteralAtom).collect(),
    ))
}

pub(super) fn contains_key(shape: &Type, key: &Type, ctx: &ExprInferContext<'_>) -> bool {
    if let Some(key) = host_key_type(key) {
        return contains_key(shape, &key, ctx);
    }
    if let Type::Union(keys) = key {
        return !keys.is_empty() && keys.iter().all(|key| contains_key(shape, key, ctx));
    }
    if let Type::Union(shapes) = shape {
        return !shapes.is_empty() && shapes.iter().all(|shape| contains_key(shape, key, ctx));
    }
    if let Type::Named {
        module: Some(module),
        name,
        args,
    } = shape
    {
        if module == "std.js.Record" && name == "KeyPaths" {
            let [record, Type::LiteralAtom(separator), Type::LiteralAtom(suffix)] = args.as_slice()
            else {
                return false;
            };
            return !separator.is_empty()
                && !suffix.is_empty()
                && contains_key_path(record, key, separator, suffix, ctx);
        }
    }
    if dictionary_value(shape, key, ctx).is_some() {
        return true;
    }
    if let Type::Named {
        module: Some(module),
        name,
        args,
    } = key
    {
        if module == "std.js.StringKeys" && name == "StringKeys" {
            if let [domain] = args.as_slice() {
                return shape == domain
                    || matches!((record_keys(domain, ctx), record_keys(shape, ctx)),
                        (Some(RecordKeys::Finite(source)), Some(RecordKeys::Finite(target)))
                            if source.is_subset(&target));
            }
        }
    }
    let Type::LiteralAtom(key) = key else {
        return false;
    };
    match shape {
        Type::Map(fields) => fields
            .iter()
            .any(|field| crate::support::js_binding_registry::record_key_matches(&field.key, key)),
        _ => {
            super::record_shape_bound::declared_field(shape, key, false, ctx).is_some()
                || public_record_field(shape.clone(), key, ctx).is_some()
        }
    }
}

fn contains_key_path(
    record: &Type,
    key: &Type,
    separator: &str,
    suffix: &str,
    ctx: &ExprInferContext<'_>,
) -> bool {
    match record_keys(record, ctx) {
        Some(RecordKeys::All) => {
            matches!(key, Type::LiteralAtom(_)) || js_record_bounds::has_string_identity(key, ctx)
        }
        Some(RecordKeys::Finite(names)) => {
            let Type::LiteralAtom(key) = key else {
                return false;
            };
            let matches_name =
                |candidate: &str| candidate == key || key.strip_suffix(suffix) == Some(candidate);
            names.iter().any(|name| {
                matches_name(name)
                    || name
                        .split_once(separator)
                        .is_some_and(|(prefix, _)| matches_name(prefix))
            })
        }
        None => false,
    }
}

pub(super) fn record_keys(record: &Type, ctx: &ExprInferContext<'_>) -> Option<RecordKeys> {
    if dictionary_value(record, &Type::LiteralAtom(String::new()), ctx).is_some() {
        return Some(RecordKeys::All);
    }
    match record {
        Type::Named {
            module: Some(module),
            name,
            args,
        } if module == "std.js.Object" && name == "Object" && args.is_empty() => {
            Some(RecordKeys::Finite(BTreeSet::new()))
        }
        Type::Map(fields) => Some(RecordKeys::Finite(
            fields
                .iter()
                .map(|field| serde_json::from_str(&field.key).unwrap_or_else(|_| field.key.clone()))
                .collect(),
        )),
        Type::Named { module, name, .. } => {
            let path = crate::terlan_hir::public_type_path(
                module.as_deref().unwrap_or(ctx.current_module),
                name,
            );
            if let Some(keys) =
                crate::support::js_binding_registry::typescript_record_key_domain(&path)
            {
                return Some(keys);
            }
            let fields = ctx.struct_fields.get(name)?;
            let keys = fields
                .keys()
                .filter(|key| public_record_field(record.clone(), key, ctx).is_some());
            Some(RecordKeys::Finite(keys.cloned().collect()))
        }
        Type::Union(members) => {
            let (first, rest) = members.split_first()?;
            let mut common = record_keys(first, ctx)?;
            for member in rest {
                common.intersect(record_keys(member, ctx)?);
            }
            Some(common)
        }
        _ => None,
    }
}

pub(super) fn dictionary_value(
    shape: &Type,
    key: &Type,
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    if !matches!(key, Type::LiteralAtom(_)) && !js_record_bounds::has_string_identity(key, ctx) {
        return None;
    }
    crate::compiler::typeck::type_system::record_property_at::dictionary_type(shape)
        .map(|(value, _)| value)
}

pub(super) fn check(
    bound: &FunctionBound,
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let [shape, key] = bound.trait_args.as_slice() else {
        return Err(format!(
            "unproven record key: `{context}` requires a record and key"
        ));
    };
    let shape = structural_evidence_type(shape, ctx, subst);
    let key = structural_evidence_type(key, ctx, subst);
    let write = is_js_record_bound(&bound.trait_name, "WritableKey", ctx);
    let forwarded = ctx.current_bounds.iter().any(|bound| {
        is_js_record_string_key_bound(&bound.trait_name, ctx)
            && (!write || is_js_record_bound(&bound.trait_name, "WritableKey", ctx))
            && matches!(bound.trait_args.as_slice(), [owner, name]
                if structural_evidence_type(owner, ctx, subst) == shape
                && structural_evidence_type(name, ctx, subst) == key)
    });
    if forwarded
        || if write {
            crate::compiler::typeck::type_system::record_property_at::is_writable_key(&shape, &key)
        } else {
            contains_key(&shape, &key, ctx)
        }
    {
        return Ok(());
    }
    if write {
        return Err(format!(
            "unproven record key: `{context}` cannot use {} as a writable key of {}",
            pretty_type(&key),
            pretty_type(&shape)
        ));
    }
    Err(format!(
        "unproven record key: `{context}` cannot use {} as a key of {}",
        pretty_type(&key),
        pretty_type(&shape)
    ))
}

pub(super) fn check_arguments(
    bound: &FunctionBound,
    params: &[Type],
    args: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    if is_js_record_bound(&bound.trait_name, "WritableKey", ctx) {
        // A structurally compatible argument can still carry readonly fields
        // that a caller's explicit type arguments omit.
        if let [shape, key] = bound.trait_args.as_slice() {
            let expected = structural_evidence_type(shape, ctx, subst);
            let key = structural_evidence_type(key, ctx, subst);
            for (parameter, argument) in params.iter().zip(args) {
                if structural_evidence_type(parameter, ctx, subst) == expected {
                    let actual = structural_evidence_type(argument, ctx, subst);
                    if actual != expected
                        && !crate::compiler::typeck::type_system::record_property_at::is_writable_key(&actual, &key)
                    {
                        return Err(format!(
                            "unproven record key: {} is not a writable key of {}",
                            pretty_type(&key),
                            pretty_type(&actual)
                        ));
                    }
                }
            }
        }
    }
    for (param, arg) in params.iter().zip(args) {
        let param = expand_type_aliases(param, ctx.aliases);
        let arg = structural_evidence_type(arg, ctx, subst);
        for subject in &bound.trait_args {
            if let Type::Var(subject) = subject {
                if js_record_bounds::has_unchecked_slot(&param, &arg, *subject) {
                    return Err("unproven record key: Dynamic cannot establish a record key".into());
                }
            }
        }
    }
    Ok(())
}
