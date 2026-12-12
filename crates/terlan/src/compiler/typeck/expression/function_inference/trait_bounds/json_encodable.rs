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
    let concrete = expand_type_aliases(
        &qualify_imported_named_heads(&apply_subst(ty, subst), ctx),
        ctx.aliases,
    );
    match &concrete {
        Type::Binary
        | Type::Bool
        | Type::LiteralBool(_)
        | Type::Int
        | Type::LiteralInt(_)
        | Type::Float
        | Type::Never => Ok(()),
        Type::Map(fields) => fields.iter().try_for_each(|f| {
            check(&f.value, context, ctx, subst).map_err(|e| format!("field `{}`: {e}", f.key))
        }),
        Type::List(item) => check(item, context, ctx, subst),
        Type::Named { module, name, args }
            if module.as_deref() == Some("std.collections.List") && name == "List" =>
        {
            match args.as_slice() {
                [item] => check(item, context, ctx, subst),
                _ => Err(format!("at `{context}` call site: expected List[T]")),
            }
        }
        Type::Named { module, name, args }
            if name == "Map"
                && module.as_deref() == Some("std.collections.Map")
                && matches!(args.as_slice(), [Type::Binary, _]) =>
        {
            check(&args[1], context, ctx, subst)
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
