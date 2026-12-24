use super::*;

/// A widening cast keeps the operand. A conversion must have an executable
/// witness, selected while the lexical types and provider identities are known.
pub(super) fn infer_syntax_cast_expr(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let Some((source, target)) = cast_types(expr, locals, ctx, subst, errors) else {
        return Type::Dynamic;
    };
    if !is_subtype_with_aliases(&source, &target, ctx.aliases)
        && convert(expr, &source, &target, ctx, subst).is_none()
    {
        errors.push(format!(
            "cast from {} to {} requires trait-backed conversion resolution before backend emission",
            pretty_type(&source),
            pretty_type(&target)
        ));
    }
    target
}

fn cast_types(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<(Type, Type)> {
    let ([source], Some(text)) = (expr.children.as_slice(), expr.text.as_deref()) else {
        errors.push("cast requires a source and target type".to_string());
        return None;
    };
    let inferred = infer_syntax_expr(source, locals, ctx, subst, errors);
    let Some(target) = parse_explicit_type(text, ctx) else {
        errors.push(format!("invalid cast target type `{text}`"));
        return None;
    };
    let source = qualify_imported_named_heads(&apply_subst(&inferred, subst), ctx);
    let target = qualify_imported_named_heads(&apply_subst(&target, subst), ctx);
    Some((source, target))
}

/// A representation-preserving cast has no effects of its own. A conversion
/// has the same purity requirement as calling the trait method explicitly.
pub(super) fn effectful_conversion(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    if !ctx.trait_signatures.iter().any(|(name, signature)| {
        conversion_contract(name, ctx) && !signature.methods["convert"].pure
    }) {
        return false;
    }
    cast_types(expr, locals, ctx, &mut subst.clone(), &mut Vec::new())
        .is_some_and(|(source, target)| !is_subtype_with_aliases(&source, &target, ctx.aliases))
}

/// Only the two-parameter conversion contract can authorize a cast. The
/// source-visible name may be an alias, and a method named convert alone
/// carries no evidence about the destination.
fn conversion_contract(name: &str, ctx: &ExprInferContext<'_>) -> bool {
    let Some(signature) = ctx.trait_signatures.get(name) else {
        return false;
    };
    let [from, to] = signature.type_params.as_slice() else {
        return false;
    };
    let Some(method) = signature.methods.get("convert") else {
        return false;
    };
    let [param] = method.params.as_slice() else {
        return false;
    };
    !param.is_mutable
        && param.ty == *from
        && method.return_type == *to
        && (method.declared_by == "std.core.String.Convertable"
            || method.declared_by
                == crate::terlan_hir::public_type_path(ctx.current_module, "Convertable"))
}

fn convert(
    expr: &SyntaxExprOutput,
    source: &Type,
    target: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<()> {
    let args = std::slice::from_ref(source);
    let normalize =
        |ty: &Type| qualify_imported_named_heads(&expand_type_aliases(ty, ctx.aliases), ctx);
    let destination = normalize(target);
    for bound in ctx.current_bounds {
        let [from, to] = bound.trait_args.as_slice() else {
            continue;
        };
        if conversion_contract(&bound.trait_name, ctx)
            && normalize(&apply_subst(from, subst)) == normalize(source)
            && normalize(&apply_subst(to, subst)) == destination
        {
            let result = calls::infer_current_bound_receiver_call(
                expr,
                Some(bound),
                "convert",
                args,
                ctx,
                subst,
            )
            .ok()??;
            return (normalize(&result) == destination).then_some(());
        }
    }

    let mut matched: Option<(&ResolvedTraitMethod, _)> = None;
    for ((name, method), candidates) in ctx.trait_method_calls {
        if method != "convert" || !conversion_contract(name, ctx) {
            continue;
        }
        for candidate in candidates {
            let mut trial = subst.clone();
            let Ok(result) = candidate.infer_call(name, Some((method, &[])), args, ctx, &mut trial)
            else {
                continue;
            };
            if normalize(&apply_subst(&result, &trial)) != destination {
                continue;
            }
            if let Some((previous, _)) = matched.as_ref() {
                // Both the canonical and the aliased import can denote one instance.
                if previous.provider_module == candidate.provider_module
                    && previous.dispatch_trait_name == candidate.dispatch_trait_name
                    && previous.impl_type_args == candidate.impl_type_args
                {
                    continue;
                }
                return None;
            }
            matched = Some((candidate, trial));
        }
    }
    let (selected, trial) = matched?;
    calls::record_trait_dispatch(expr, selected, "convert", &[], &trial)?;
    *subst = trial;
    Some(())
}
