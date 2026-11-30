use super::*;

/// Infers an anonymous function expression.
pub(crate) fn infer_syntax_fun_expr(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    infer_syntax_fun_expr_with_context(expr, None, locals, ctx, subst, errors)
}

/// Infers an anonymous function from a callable argument's expected type.
///
/// Unannotated lambda parameters inherit the expected parameter types. This
/// preserves nominal receiver identity inside callbacks passed to generic
/// imported functions instead of treating every parameter as `Dynamic`.
pub(crate) fn infer_syntax_fun_expr_with_expected(
    expr: &SyntaxExprOutput,
    expected: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let expected = apply_subst(expected, subst);
    let Type::Function { params, ret } = &expected else {
        return None;
    };
    if expr
        .clauses
        .iter()
        .any(|clause| clause.patterns.len() != params.len())
    {
        return None;
    }
    Some(infer_syntax_fun_expr_with_context(
        expr,
        Some((params, ret.as_ref())),
        locals,
        ctx,
        subst,
        errors,
    ))
}

/// Shared lambda inference with optional bidirectional callable context.
fn infer_syntax_fun_expr_with_context(
    expr: &SyntaxExprOutput,
    expected: Option<(&[Type], &Type)>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let union = expr
        .clauses
        .iter()
        .map(|clause| {
            let mut clause_locals = locals.clone();
            let mut clause_subst = subst.clone();
            let mut variables = HashMap::new();
            let mut next_variable =
                next_function_type_var(&locals.values().cloned().collect::<Vec<_>>(), subst)
                    .max(ctx.fresh_type_var_floor)
                    .max(ctx.next_inference_var.get());
            let parameters = clause
                .patterns
                .iter()
                .enumerate()
                .map(|(index, _)| {
                    let inferred = if let Some(annotation) =
                        clause.parameter_types.get(index).and_then(Option::as_ref)
                    {
                        match parse_type_expr(
                            &annotation.text,
                            ctx.alias_names,
                            &mut variables,
                            &mut next_variable,
                        ) {
                            Some(ty) => qualify_type_names(
                                &expand_type_aliases(&ty, ctx.aliases),
                                ctx.imported_type_names,
                            ),
                            None => {
                                errors.push(format!(
                                    "invalid lambda parameter type `{}`",
                                    annotation.text
                                ));
                                Type::Dynamic
                            }
                        }
                    } else {
                        expected
                            .and_then(|(params, _)| params.get(index))
                            .map(|parameter| apply_subst(parameter, &clause_subst))
                            .unwrap_or(Type::Dynamic)
                    };
                    if let Some(expected_parameter) =
                        expected.and_then(|(params, _)| params.get(index))
                    {
                        if let Err(message) =
                            unify(expected_parameter, &inferred, &mut clause_subst)
                        {
                            errors.push(message);
                        }
                    }
                    apply_subst(&inferred, &clause_subst)
                })
                .collect::<Vec<_>>();
            ctx.reserve_fresh_types(parameters.iter());
            if !clause.parameter_types.is_empty()
                && clause.parameter_types.len() != clause.patterns.len()
            {
                errors.push(
                    "lambda parameter annotation count does not match its patterns".to_string(),
                );
            }
            for (pattern, parameter) in clause.patterns.iter().zip(&parameters) {
                if let Err(error) = check_syntax_pattern(
                    pattern,
                    parameter,
                    ctx.aliases,
                    Some(ctx),
                    &mut clause_locals,
                    &mut clause_subst,
                ) {
                    errors.push(error);
                }
            }
            let inferred =
                infer_syntax_expr(&clause.body, &clause_locals, ctx, &mut clause_subst, errors);
            if let Some((_, expected_return)) = expected {
                if let Err(message) = unify(expected_return, &inferred, &mut clause_subst) {
                    errors.push(message);
                }
            }
            super::super::super::binding_type_observations::record(
                &clause.patterns,
                &clause_locals,
                &clause_subst,
            );
            Type::Function {
                params: expected
                    .map(|(params, _)| {
                        params
                            .iter()
                            .map(|parameter| apply_subst(parameter, subst))
                            .collect()
                    })
                    .unwrap_or_else(|| {
                        parameters
                            .iter()
                            .map(|parameter| apply_subst(parameter, &clause_subst))
                            .collect()
                    }),
                ret: Box::new(apply_subst(&inferred, &clause_subst)),
            }
        })
        .collect::<Vec<_>>();
    normalize_union(union)
}
