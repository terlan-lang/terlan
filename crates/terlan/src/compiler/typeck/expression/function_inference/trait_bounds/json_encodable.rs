//! Structural evidence for the JSON package's closed set of encodable values.
use super::*;

pub(super) fn is_bound(name: &str, ctx: &ExprInferContext<'_>) -> bool {
    name == "std.data.Json.JsonEncodable"
        || (name == "JsonEncodable"
            && (ctx.current_module == "std.data.Json"
                || ctx.imported_traits.get(name).is_some_and(|t| {
                    t.source_module == "std.data.Json" && t.source_name == "JsonEncodable"
                })))
}

pub(super) fn check(
    ty: &Type,
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    check_inner(ty, context, ctx, subst, &mut Vec::new())
}

fn check_inner(
    ty: &Type,
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    active_aliases: &mut Vec<(Option<String>, String)>,
) -> Result<(), String> {
    let concrete = qualify_imported_named_heads(&apply_subst(ty, subst), ctx);
    if let Type::Named { module, name, .. } = &concrete {
        let identity = (module.clone(), name.clone());
        if active_aliases.contains(&identity) {
            return Err(format!(
                "at `{context}` call site: recursive type {} has no JSON encoding",
                pretty_type(&concrete)
            ));
        }
        let expanded = expand_type_aliases(&concrete, ctx.aliases);
        if expanded != concrete {
            active_aliases.push(identity);
            let result = check_inner(&expanded, context, ctx, subst, active_aliases);
            active_aliases.pop();
            return result;
        }
    }
    match &concrete {
        Type::Binary
        | Type::Bool
        | Type::LiteralBool(_)
        | Type::Int
        | Type::LiteralInt(_)
        | Type::Float
        | Type::Never => Ok(()),
        Type::Map(fields) => fields.iter().try_for_each(|f| {
            check_inner(&f.value, context, ctx, subst, active_aliases)
                .map_err(|e| format!("field `{}`: {e}", f.key))
        }),
        Type::Union(items) => items
            .iter()
            .try_for_each(|item| check_inner(item, context, ctx, subst, active_aliases)),
        Type::List(item) => check_inner(item, context, ctx, subst, active_aliases),
        Type::Named { module, name, args }
            if module.as_deref() == Some("std.collections.List") && name == "List" =>
        {
            match args.as_slice() {
                [item] => check_inner(item, context, ctx, subst, active_aliases),
                _ => Err(format!("at `{context}` call site: expected List[T]")),
            }
        }
        Type::Named { module, name, args }
            if name == "Map"
                && module.as_deref() == Some("std.collections.Map")
                && matches!(args.as_slice(), [Type::Binary, _]) =>
        {
            check_inner(&args[1], context, ctx, subst, active_aliases)
        }
        Type::Named { module, name, .. }
            if name == "Json"
                && (module.as_deref() == Some("std.data.Json")
                    || (module.is_none() && ctx.current_module == "std.data.Json")) =>
        {
            Ok(())
        }
        Type::Var(_)
            if ctx.current_bounds.iter().any(|bound| {
                is_bound(&bound.trait_name, ctx)
                    && bound.trait_args.as_slice() == [concrete.clone()]
            }) =>
        {
            Ok(())
        }
        _ => Err(format!(
            "at `{context}` call site: {} has no JSON encoding",
            pretty_type(&concrete)
        )),
    }
}
