use super::*;

/// Infers an anonymous function expression.
pub(crate) fn infer_syntax_fun_expr(
    expr: &SyntaxExprOutput,
    expected: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let contract = expected.map(|ty| expand_type_aliases(&apply_subst(ty, subst), ctx.aliases));
    let (expected_parameters, expected_result) = match &contract {
        Some(Type::Function { params, ret } | Type::Callable { params, ret, .. }) => {
            ctx.reserve_fresh_types(params.iter().chain(std::iter::once(ret.as_ref())));
            (params.as_slice(), Some(ret.as_ref()))
        }
        _ => (&[][..], None),
    };
    let union = expr
        .clauses
        .iter()
        .map(|clause| {
            let mut clause_locals = locals.clone();
            let mut clause_subst = subst.clone();
            let mut variables = HashMap::new();
            // Lambda annotations can refer to the enclosing callable's
            // parameters. Reuse their instantiated identities, including
            // parameters introduced by a generic receiver.
            if clause.parameter_types.iter().any(Option::is_some) {
                variables.extend(
                    ctx.current_type_parameters
                        .iter()
                        .map(|(&id, &name)| (name.to_owned(), id)),
                );
            }
            let mut next_variable = ctx.fresh_start(next_function_type_var(
                &locals.values().cloned().collect::<Vec<_>>(),
                subst,
            ));
            let parameters = clause
                .patterns
                .iter()
                .enumerate()
                .map(|(index, _)| {
                    let Some(annotation) =
                        clause.parameter_types.get(index).and_then(Option::as_ref)
                    else {
                        return expected_parameters.get(index).cloned().unwrap_or_else(|| {
                            let id = next_variable;
                            next_variable += 1;
                            Type::Var(id)
                        });
                    };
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
                if let Err(error) = check_binding_pattern(
                    pattern,
                    parameter,
                    ctx,
                    &mut clause_locals,
                    &mut clause_subst,
                ) {
                    errors.push(error);
                }
            }
            let inferred = infer_syntax_expr_in_context(
                &clause.body,
                expected_result,
                &clause_locals,
                ctx,
                &mut clause_subst,
                errors,
            );
            super::super::super::binding_type_observations::record(
                &clause.patterns,
                &clause_locals,
                &clause_subst,
            );
            let params: Vec<_> = parameters
                .iter()
                .map(|parameter| apply_subst(parameter, &clause_subst))
                .collect();
            if !expected_parameters.is_empty()
                && expected_parameters.len() == params.len()
                && clause.parameter_types.iter().flatten().count() < params.len()
            {
                checked_receiver_calls::lambda::record(expr, &params, ctx);
            }
            Type::Function {
                params,
                ret: Box::new(apply_subst(&inferred, &clause_subst)),
            }
        })
        .collect::<Vec<_>>();
    normalize_union(union)
}
