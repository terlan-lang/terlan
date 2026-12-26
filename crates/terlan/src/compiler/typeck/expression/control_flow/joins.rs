//! Validate the constructor identity retained at inferred control-flow joins.
use super::*;

/// A tag and a scalar payload cannot distinguish two nominal enum owners.
/// Report the ambiguity at the join before lowering discards either owner.
pub(super) fn join(
    expr: &SyntaxExprOutput,
    branches: Vec<Type>,
    ctx: &ExprInferContext<'_>,
    errors: &mut Vec<String>,
) -> Type {
    // Two open branches can specialize to different layouts, for example
    // a projected field and its enclosing record. Keep the checked join
    // whenever an open producer shares an exit with another value.
    let mut has_open = false;
    let mut has_value = false;
    let needs_storage = branches.iter().any(|ty| {
        match ty {
            Type::Never | Type::Placeholder => return false,
            Type::Var(id) if !ctx.current_type_parameters.contains_key(id) => return false,
            Type::Term | Type::Dynamic => has_open = true,
            _ => {}
        }
        let shared = has_value && has_open;
        has_value = true;
        shared
    });
    let result = normalize_union(branches);
    let target = match result {
        Type::Term if needs_storage => Some(crate::terlan_typeck::CoreType::Term),
        Type::Dynamic if needs_storage => Some(crate::terlan_typeck::CoreType::Dynamic),
        _ => None,
    };
    crate::terlan_typeck::checked_receiver_calls::record_control(expr, target);
    let Type::Union(alternatives) = &result else {
        return result;
    };
    if !alternatives
        .iter()
        .any(|arm| matches!(arm, Type::Tuple(_) | Type::Named { .. }))
    {
        return result;
    }
    let expanded = expand_type_aliases(&result, ctx.aliases);
    let Type::Union(members) = &expanded else {
        return result;
    };
    let mut owners = HashMap::new();
    for member in members {
        let Type::Tuple(items) = member else { continue };
        let [Type::LiteralAtom(tag), Type::Named { module, name, args }] = items.as_slice() else {
            continue;
        };
        let provider = module.as_deref().unwrap_or(ctx.current_module);
        let valued = if provider == ctx.current_module {
            ctx.local_valued_unions.contains_key(name)
        } else {
            ctx.interface_map
                .get(provider)
                .is_some_and(|interface| interface.valued_unions.contains_key(name))
        };
        if !args.is_empty() || !valued {
            continue;
        }
        let owner = (provider, name);
        if let Some(first) = owners.insert(tag, owner) {
            if first != owner {
                let message = format!(
                    "ambiguous payload for tag `{tag}` from `{}.{}` and `{provider}.{name}`. Convert both branches to one enum or use distinct tags",
                    first.0, first.1
                );
                // Keep the innermost offending join when its result also
                // flows through an enclosing case or handler.
                let nested = errors.iter().any(|error| {
                    let diagnostic =
                        expression_error_to_diagnostic(error.clone(), expr.span.into());
                    diagnostic.message == message
                        && diagnostic.span.start >= expr.span.start
                        && diagnostic.span.end <= expr.span.end
                });
                if !nested {
                    errors.push(spanned_expression_error(expr.span.into(), message));
                }
                break;
            }
        }
    }
    result
}
