//! The JSON reader has a closed result domain. Omitting its result argument
//! requests the original JSON subtree, even when a caller expects a scalar.
use super::*;

pub(super) fn is_bound(name: &str, ctx: &ExprInferContext<'_>) -> bool {
    name == "std.data.Json.JsonReadable"
        || (name == "JsonReadable"
            && (ctx.current_module == "std.data.Json"
                || ctx.imported_traits.get(name).is_some_and(|t| {
                    t.source_module == "std.data.Json" && t.source_name == "JsonReadable"
                })))
}

fn json(ty: &Type, ctx: &ExprInferContext<'_>) -> bool {
    matches!(ty, Type::Named {module, name, args} if name == "Json" && args.is_empty() &&
        (matches!(module.as_deref(), Some("std.data.Json" | "std.data")) ||
        (module.is_none() && ctx.current_module == "std.data.Json")))
}

pub(in super::super) fn bind_default(
    scheme: &FunctionScheme,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let [bound] = scheme.bounds.as_slice() else {
        return Ok(());
    };
    let [Type::Var(id)] = bound.trait_args.as_slice() else {
        return Ok(());
    };
    if is_bound(&bound.trait_name, ctx)
        && matches!(scheme.params.as_slice(), [receiver, Type::Binary | Type::Int] if json(receiver,ctx))
    {
        bind_var(
            *id,
            Type::Named {
                module: Some("std.data.Json".into()),
                name: "Json".into(),
                args: vec![],
            },
            subst,
        )?;
    }
    Ok(())
}

pub(super) fn check(ty: &Type, context: &str, ctx: &ExprInferContext<'_>) -> Result<(), String> {
    if matches!(ty, Type::Binary | Type::Bool | Type::Int | Type::Float)
        || json(ty, ctx)
        || (matches!(ty, Type::Var(_))
            && ctx.current_bounds.iter().any(|bound| {
                is_bound(&bound.trait_name, ctx)
                    && bound.trait_args.as_slice() == std::slice::from_ref(ty)
            }))
    {
        return Ok(());
    }
    Err(format!("expected trait bound JsonReadable at `{context}` call site: cannot read {} from JSON, expected Json, String, Int, Float or Bool",pretty_type(ty)))
}
