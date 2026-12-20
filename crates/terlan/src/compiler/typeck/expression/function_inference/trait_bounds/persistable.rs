//! Reject forbidden values inside the standard persistence bound. Checking
//! this evidence does not authorize a runtime snapshot or expose any fields.
use super::*;

const PERSISTABLE: &str = "std.vm.PersistentActor.Persistable";

pub(super) fn check(
    name: &str,
    state: &Type,
    context: &str,
    ctx: &ExprInferContext<'_>,
) -> Result<(), String> {
    if name != PERSISTABLE
        && !(name == "Persistable" && ctx.current_module == "std.vm.PersistentActor")
        && !ctx.imported_traits.get(name).is_some_and(|item| {
            item.source_module == "std.vm.PersistentActor" && item.source_name == "Persistable"
        })
    {
        return Ok(());
    }
    let reject = |reason: String| {
        format!(
            "non_persistable_state: `{context}` requires Persistable[{}], {reason}",
            pretty_type(state)
        )
    };
    // A generic record can recur at larger arguments on every edge.
    // Count the complete instantiated shape before copying or hashing it.
    let mut remaining = 100_000;
    let mut pending = vec![state.clone()];
    let mut visited = HashSet::new();
    while let Some(ty) = pending.pop() {
        if !charge_shape(&ty, 0, &mut remaining) {
            return Err(reject(
                "persistence evidence exceeds the type expansion limit".to_owned(),
            ));
        }
        let ty = qualify_imported_named_heads(&expand_type_aliases(&ty, ctx.aliases), ctx);
        if !visited.insert(ty.clone()) {
            continue;
        }
        if trait_bound_is_explicitly_denied(name, std::slice::from_ref(&ty), ctx) {
            return Err(reject(format!(
                "persistence of {} is explicitly denied",
                pretty_type(&ty)
            )));
        }
        match &ty {
            Type::Named { module, name, args } => {
                let owner = module.as_deref().unwrap_or(ctx.current_module);
                if matches!(
                    (owner, name.as_str()),
                    (
                        "std.vm.Process",
                        "Process" | "Entry" | "Timer" | "Monitor" | "Resource" | "ResourceKind"
                    ) | ("std.vm.Message", "Message")
                        | ("std.vm.Supervisor", "Persistence")
                ) {
                    return Err(reject(format!("{} belongs to an actor", pretty_type(&ty))));
                }
                // Only VM value codecs can justify storing opaque values
                // without examining their representation. Always check their
                // type arguments, including empty containers.
                if has_value_codec(owner, name) {
                    pending.extend(args.iter().cloned());
                    continue;
                }
                if owner == ctx.current_module {
                    if let Some(alias) = ctx.aliases.get(name).filter(|alias| alias.is_opaque) {
                        if alias.body == Type::Never || alias.params.len() != args.len() {
                            return Err(reject(format!(
                                "{} has no durable representation",
                                pretty_type(&ty)
                            )));
                        }
                        let mapping = alias
                            .params
                            .iter()
                            .copied()
                            .zip(args.iter().cloned())
                            .collect();
                        pending.push(substitute_type_vars(&alias.body, &mapping));
                        continue;
                    }
                    if let Some(scheme) = ctx.struct_schemes.get(name) {
                        if scheme.params.len() != args.len() {
                            return Err(reject(format!("incomplete record {}", pretty_type(&ty))));
                        }
                        let mapping = scheme
                            .params
                            .iter()
                            .copied()
                            .zip(args.iter().cloned())
                            .collect();
                        pending.extend(
                            scheme
                                .fields
                                .iter()
                                .map(|(_, field)| substitute_type_vars(field, &mapping)),
                        );
                        continue;
                    }
                    if let Some(fields) = ctx.struct_fields.get(name) {
                        let mut ordered = fields.iter().collect::<Vec<_>>();
                        ordered.sort_by_key(|(key, _)| *key);
                        pending.extend(ordered.into_iter().map(|(_, field)| field.clone()));
                        continue;
                    }
                } else if let Some(provider) = ctx.interface_map.get(owner) {
                    // Interfaces deliberately hide opaque bodies. A blanket
                    // implementation alone is no proof that a handle is data.
                    if provider.opaque_types.contains(name) {
                        return Err(reject(format!(
                            "{} has no public durable representation",
                            pretty_type(&ty)
                        )));
                    }
                    if let Some(fields) = provider.struct_fields.get(name) {
                        let params = provider
                            .type_params
                            .get(name)
                            .map(Vec::as_slice)
                            .unwrap_or_default();
                        if params.len() != args.len() {
                            return Err(reject(format!("incomplete record {}", pretty_type(&ty))));
                        }
                        for field in fields {
                            let ty = construction::interface_field_type(
                                provider,
                                params,
                                &field.annotation,
                                args,
                                ctx,
                            )
                            .ok_or_else(|| {
                                reject(format!("invalid field type for {name}.{}", field.name))
                            })?;
                            pending.push(ty);
                        }
                        continue;
                    }
                }
                pending.extend(args.iter().cloned());
            }
            Type::Tuple(items) | Type::Union(items) => pending.extend(items.iter().cloned()),
            Type::List(element) | Type::Array { elem: element, .. } => {
                pending.push((**element).clone())
            }
            Type::Map(fields) => pending.extend(fields.iter().map(|f| f.value.clone())),
            Type::Var(_)
                if !current_bounds_satisfy_trait_bound(name, std::slice::from_ref(&ty), ctx) =>
            {
                return Err(reject(format!(
                    "missing Persistable evidence for {}",
                    pretty_type(&ty)
                )));
            }
            Type::Term | Type::Dynamic | Type::Existential { .. } => {
                return Err(reject(format!(
                    "{} hides the stored value type",
                    pretty_type(&ty)
                )));
            }
            Type::Function { .. } | Type::Callable { .. } => {
                return Err(reject("a callable cannot be restored as data".to_owned()))
            }
            _ => {}
        }
    }
    Ok(())
}

/// These VM terms have a structural encoding independent of native handles.
fn has_value_codec(owner: &str, name: &str) -> bool {
    matches!(
        (owner, name),
        ("std.vm.Bytes", "Bytes")
            | ("std.vm.BitString", "BitString")
            | ("std.collections.List", "List")
            | ("std.collections.Map", "Map")
            | ("std.collections.Set", "Set")
    )
}

/// Bound both the depth of nested substitutions and total type traversal.
/// A cyclic record at unchanged type arguments terminates in the visited set.
fn charge_shape(ty: &Type, depth: usize, remaining: &mut usize) -> bool {
    if *remaining == 0 || depth >= 256 {
        return false;
    }
    *remaining -= 1;
    let mut child = |item: &Type| charge_shape(item, depth + 1, remaining);
    match ty {
        Type::Tuple(items)
        | Type::Union(items)
        | Type::Named { args: items, .. }
        | Type::Apply { args: items, .. } => items.iter().all(child),
        Type::Array { elem, .. } | Type::List(elem) | Type::Existential { body: elem, .. } => {
            child(elem)
        }
        Type::Map(fields) => fields.iter().all(|field| child(&field.value)),
        Type::Function { params, ret } => params.iter().all(&mut child) && child(ret),
        Type::Callable {
            params,
            ret,
            effects,
        } => params.iter().all(&mut child) && child(ret) && child(effects),
        _ => true,
    }
}
