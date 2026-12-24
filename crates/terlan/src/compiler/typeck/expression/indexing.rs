use super::*;

/// Preserve each fixed position's checked type before trying nominal IndexGet.
/// Arrays have a common element type, but heterogeneous tuples need an
/// exact position. A missing projection is never evidence for a result type.
pub(super) fn infer_syntax_index(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let [target, index] = expr.children.as_slice() else {
        errors.push("index read requires a target and an index".to_string());
        return Type::Dynamic;
    };
    let before = errors.len();
    let target = infer_syntax_expr(target, locals, ctx, subst, errors);
    let key_expr = index;
    let index = infer_syntax_expr(index, locals, ctx, subst, errors);
    if errors.len() != before {
        return Type::Dynamic;
    }
    let resolved = expand_type_aliases(&apply_subst(&target, subst), ctx.aliases);
    let key = expand_type_aliases(&apply_subst(&index, subst), ctx.aliases);
    let length = match &resolved {
        Type::Tuple(items) => Some(items.len()),
        Type::Array {
            size: types::ArraySize::Known(n),
            ..
        } => Some(*n),
        _ => None,
    };
    let position = match &key {
        Type::LiteralInt(n) => Some(*n),
        Type::Int
            if length.is_some()
                && matches!(
                    key_expr.kind,
                    SyntaxExprKind::BinaryOp | SyntaxExprKind::UnaryOp
                ) =>
        {
            core_expr_lowering::core_expr_from_syntax(key_expr)
                .as_ref()
                .and_then(core_expr_lowering::constant_index)
        }
        _ => None,
    };
    if let (Some(length), Some(position)) = (length, position) {
        if let Some(slot) = usize::try_from(position).ok().filter(|slot| *slot < length) {
            if let Type::Tuple(items) = &resolved {
                super::super::checked_receiver_calls::record_index_dispatch(expr, true);
                return items[slot].clone();
            }
        } else {
            errors.push(format!(
                "index {position} is out of bounds for {}\nvalid indices: 0..{}",
                pretty_type(&resolved),
                length.saturating_sub(1)
            ));
            return Type::Dynamic;
        }
    }
    if let Some(elem) = sequence_element(&resolved) {
        if key == Type::Dynamic {
            errors.push(spanned_expression_error(
                key_expr.span.into(),
                "sequence index requires Int, found Dynamic; narrow the index first",
            ));
            return Type::Dynamic;
        }
        if let Err(message) = unify(&Type::Int, &key, subst) {
            errors.push(message);
        } else {
            super::super::checked_receiver_calls::record_index_dispatch(expr, true);
        }
        return elem.clone();
    }
    infer_index_operation(
        expr,
        IndexOperation::Read,
        &[target, index],
        ctx,
        subst,
        errors,
    )
}

/// The public result of indexed assignment is Unit. The mutable receiver's
/// replacement belongs to write-back, never to the surrounding expression.
pub(super) fn infer_syntax_index_assign(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    if expr.children.len() != 3 {
        errors.push("malformed indexed assignment expression".to_string());
        return Type::Dynamic;
    }
    let before = errors.len();
    let arguments = expr
        .children
        .iter()
        .map(|child| infer_syntax_expr(child, locals, ctx, subst, errors))
        .collect::<Vec<_>>();
    if errors.len() != before {
        return Type::Dynamic;
    }
    infer_index_operation(expr, IndexOperation::Write, &arguments, ctx, subst, errors)
}

#[derive(Clone, Copy)]
enum IndexOperation {
    Read,
    Write,
}

impl IndexOperation {
    fn contract(self) -> (&'static str, &'static str) {
        match self {
            Self::Read => ("IndexGet", "get_at"),
            Self::Write => ("IndexSet", "set_at"),
        }
    }
}

/// Index dispatch depends on the collection, key and (for writes) value.
/// Dynamic can supply only positions explicitly declared Dynamic, even when
/// there is currently a single visible implementation.
pub(super) fn accepts_index_arguments(
    trait_name: &str,
    method: Option<&str>,
    actual: &[Type],
    declared: &[Type],
    ctx: &ExprInferContext,
) -> bool {
    if !matches!(
        (trait_name.rsplit('.').next(), method),
        (Some("IndexGet"), None | Some("get_at")) | (Some("IndexSet"), None | Some("set_at"))
    ) {
        return true;
    }
    actual
        .iter()
        .zip(declared)
        .enumerate()
        .all(|(position, (arg, param))| {
            if !matches!(arg, Type::Dynamic) {
                return true;
            }
            let expected = expand_type_aliases(param, ctx.aliases);
            if accepts_dispatch_type(arg, &expected) {
                return true;
            }
            // A write may store Dynamic when the receiver itself fixes the
            // element to Dynamic. Never infer that contract from the write.
            if position != 2 || !matches!(expected, Type::Var(_)) {
                return false;
            }
            let mut owner = HashMap::new();
            unify(
                &expand_type_aliases(&declared[0], ctx.aliases),
                &expand_type_aliases(&actual[0], ctx.aliases),
                &mut owner,
            )
            .is_ok()
                && accepts_dispatch_type(arg, &apply_subst(&expected, &owner))
        })
}

/// Reads and writes share alias handling, bound precedence and ambiguity
/// checks. Commit the inferred substitutions only after unique selection.
fn infer_index_operation(
    expr: &SyntaxExprOutput,
    operation: IndexOperation,
    args: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let (contract, method) = operation.contract();
    let arg_types = args
        .iter()
        .map(|arg| {
            let ty = apply_subst(arg, subst);
            if matches!(expand_type_aliases(&ty, ctx.aliases), Type::Dynamic) {
                Type::Dynamic
            } else {
                ty
            }
        })
        .collect::<Vec<_>>();
    let mut selected = None;
    let describe = || {
        arg_types
            .iter()
            .map(pretty_type)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let bound = unique_bound_method(method, ctx.current_bounds, ctx, subst, |bound| {
        let owner = trait_identity(&bound.trait_name, ctx);
        if owner.rsplit('.').next() != Some(contract) {
            return None;
        }
        let mut trial = subst.clone();
        let (ty, _, _) = infer_bound_method(bound, method, &arg_types, &[], ctx, &mut trial)?;
        Some((ty, trial))
    });
    match bound {
        Err(message) => {
            errors.push(spanned_expression_error(expr.span.into(), message));
            return Type::Dynamic;
        }
        Ok(Some((_, result))) => selected = Some(result),
        Ok(None) => {
            for ((trait_name, method_name), impls) in ctx.trait_method_calls {
                if method_name != method || trait_name.rsplit('.').next() != Some(contract) {
                    continue;
                }
                if trait_name.contains('.')
                    && ctx.imported_traits.values().any(|imported| {
                        crate::terlan_hir::public_type_path(
                            &imported.source_module,
                            &imported.source_name,
                        ) == *trait_name
                    })
                {
                    continue;
                }

                for impl_candidate in impls {
                    if !trait_method_candidate_matches_call(impl_candidate, &arg_types, ctx, subst)
                    {
                        continue;
                    }
                    let mut trial = subst.clone();
                    let Ok(result) =
                        impl_candidate.infer_call(trait_name, None, &arg_types, ctx, &mut trial)
                    else {
                        continue;
                    };
                    if selected.is_some() {
                        errors.push(spanned_expression_error(
                            expr.span.into(),
                            format!(
                                "ambiguous {contract}.{method} implementation for [{}]",
                                describe()
                            ),
                        ));
                        return Type::Dynamic;
                    }
                    selected = Some((result, trial));
                }
            }
        }
    }
    let Some((result, trial)) = selected else {
        let missing = match operation {
            IndexOperation::Read => "no",
            IndexOperation::Write => "cannot find",
        };
        errors.push(spanned_expression_error(
            expr.span.into(),
            format!(
                "{missing} {contract}.{method} implementation for [{}]",
                describe()
            ),
        ));
        return Type::Dynamic;
    };
    if matches!(operation, IndexOperation::Write)
        && !is_unit_named_type(&result)
        && !is_unit_literal_type(&result)
    {
        errors.push(spanned_expression_error(
            expr.span.into(),
            format!(
                "IndexSet.set_at must return Unit, found {}",
                pretty_type(&result)
            ),
        ));
        return Type::Dynamic;
    }
    if matches!(operation, IndexOperation::Read) {
        super::super::checked_receiver_calls::record_index_dispatch(expr, false);
    }
    *subst = trial;
    ctx.command_result(
        expr,
        matches!(operation, IndexOperation::Write),
        &arg_types[0],
        result,
    )
}
