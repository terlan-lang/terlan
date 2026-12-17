//! Typechecking of callable declaration clauses.

use super::*;

pub(super) fn check_syntax_callable_clauses(
    declaration: CallableDeclaration<'_>,
    environment: CallableCheckEnvironment<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let CallableDeclaration {
        label: callable_label,
        name: callable_name,
        params,
        clauses,
        scheme,
        binders,
        fallback_span,
        requires_pure_body,
        requires_trait_purity,
    } = declaration;
    let CallableCheckEnvironment {
        alias_names,
        aliases,
        expr_ctx,
        effectful_local_calls,
        conditional_local_calls,
        imported_effects,
    } = environment;
    requirement_observations::record(
        expr_ctx.current_module,
        callable_name,
        params.len(),
        fallback_span,
        scheme,
    );
    let _coverage_owner = coverage_observations::owner(
        expr_ctx.current_module,
        callable_name,
        params.len(),
        fallback_span,
    );
    let mut clause_patterns: Vec<(Vec<SyntaxPatternOutput>, Span, bool)> = Vec::new();

    if clauses.is_empty() {
        diagnostics.push(Diagnostic {
            span: fallback_span,
            message: format!("{} has no clauses", callable_label),
            severity: DiagSeverity::Error,
        });
        return;
    }

    for clause in clauses {
        let span = clause.span.into();
        if clause.patterns.len() != params.len() {
            diagnostics.push(Diagnostic {
                span,
                message: format!(
                    "{} has arity mismatch: expected {}, found {}",
                    callable_label,
                    params.len(),
                    clause.patterns.len()
                ),
                severity: DiagSeverity::Error,
            });
            continue;
        }

        let binding_types = binding_type_observations::clause();
        let (instantiated, type_parameters) = instantiate_function_body(scheme, binders);
        let mut subst = HashMap::new();
        let mut locals: HashMap<String, Type> = HashMap::new();
        for (pattern, param_type) in clause.patterns.iter().zip(instantiated.params.iter()) {
            let expanded = expand_type_aliases(param_type, aliases);
            let pattern_type =
                if super::type_system::record_property_at::is_indexed_receiver(&expanded) {
                    param_type
                } else {
                    &expanded
                };
            if let Err(message) = check_syntax_pattern(
                pattern,
                pattern_type,
                aliases,
                Some(expr_ctx),
                &mut locals,
                &mut subst,
            ) {
                diagnostics.push(Diagnostic {
                    span,
                    message,
                    severity: DiagSeverity::Error,
                });
            }
        }

        let function_values = locals
            .iter()
            .filter(|(_, value_type)| {
                matches!(
                    expand_type_aliases(value_type, aliases),
                    Type::Function { .. } | Type::Callable { .. }
                )
            })
            .map(|(name, _)| name.clone())
            .collect::<HashSet<_>>();
        let mut facts = effectful_call_facts(
            effectful_local_calls,
            conditional_local_calls,
            imported_effects,
        );
        if requires_pure_body {
            facts.conditional_function_values = Some(&function_values);
        } else {
            facts.function_values = Some(&function_values);
        }
        let mut local_expr_ctx = expr_ctx_with_current_bounds(expr_ctx, &instantiated.bounds);
        local_expr_ctx.current_type_parameters = &type_parameters;
        local_expr_ctx.effectful_calls = facts;
        let mut proven_pure_receiver_calls = Vec::new();
        if requires_pure_body {
            collect_proven_pure_receiver_calls(
                &clause.body,
                &locals,
                &local_expr_ctx,
                &subst,
                &mut proven_pure_receiver_calls,
            );
            facts.proven_pure_receiver_calls = Some(&proven_pure_receiver_calls);
            local_expr_ctx.effectful_calls = facts;
        }
        let mut local_errors = Vec::new();
        if let Some(guard) = clause.guard.as_ref() {
            refine_by_syntax_guard(guard, &mut locals, aliases, &mut subst);
            check_clause_guard_purity(
                guard,
                "function guard",
                &locals,
                &local_expr_ctx,
                &subst,
                &mut local_errors,
            );
            let guard_type = infer_syntax_expr(
                guard,
                &locals,
                &local_expr_ctx,
                &mut subst,
                &mut local_errors,
            );
            if let Err(message) = unify(&Type::Bool, &guard_type, &mut subst) {
                diagnostics.push(Diagnostic {
                    span,
                    message: format!("function guard {message}"),
                    severity: DiagSeverity::Error,
                });
            }
        }
        let bounds_error = if let Err(message) =
            check_function_bounds(&instantiated, Some(callable_name), &local_expr_ctx, &subst)
        {
            diagnostics.push(Diagnostic {
                span,
                message,
                severity: DiagSeverity::Error,
            });
            true
        } else {
            false
        };
        if requires_pure_body {
            let contract = if requires_trait_purity {
                format!("{callable_label} required pure by its trait contract")
            } else {
                format!("{callable_label} annotated @pure")
            };
            check_pure_expression_effects_with_call_facts(
                &clause.body,
                &contract,
                local_expr_ctx.templates,
                &facts,
                &mut local_errors,
            );
        }

        let expected_return = expand_interface_global_aliases(&instantiated.ret, aliases);
        let inferred = if bounds_error {
            Type::Dynamic
        } else {
            infer_syntax_expr_with_expected(
                &clause.body,
                &expected_return,
                &locals,
                &local_expr_ctx,
                &mut subst,
                &mut local_errors,
            )
            .unwrap_or_else(|| {
                infer_syntax_expr(
                    &clause.body,
                    &locals,
                    &local_expr_ctx,
                    &mut subst,
                    &mut local_errors,
                )
            })
        };

        for error in local_errors {
            diagnostics.push(expression_error_to_diagnostic(error, span));
        }

        let inferred_expanded = expand_interface_global_aliases(&inferred, aliases);

        // The result may solve inference variables, but cannot impose a new
        // equality or a concrete type on independent declaration parameters.
        let open_parameters = type_parameters
            .keys()
            .filter_map(|&id| match apply_subst(&Type::Var(id), &subst) {
                Type::Var(open) => Some(open),
                _ => None,
            })
            .collect::<HashSet<_>>();
        if let Err(message) = unify_return_type(&expected_return, &inferred_expanded, &mut subst) {
            let expected_substituted = apply_subst(&instantiated.ret, &subst);
            let inferred_substituted = apply_subst(&inferred, &subst);
            if is_subtype_with_aliases(&inferred_substituted, &expected_substituted, aliases) {
                binding_type_observations::record(&clause.patterns, &locals, &subst);
                binding_types.finish(&subst);
                clause_patterns.push((clause.patterns.clone(), span, clause.guard.is_some()));
                continue;
            }
            let revealed_expected =
                reveal_opaque_aliases(&expected_return, aliases, expr_ctx.current_module);
            let revealed_inferred =
                reveal_opaque_aliases(&inferred_expanded, aliases, expr_ctx.current_module);
            // An owner interface can qualify a public struct in the signature
            // while its spelling in the opaque body remains local. Compare both
            // using the declaration's bindings, retaining foreign identities.
            // Revealing the representation can introduce a transparent alias
            // (for example Option) after the signature has already expanded it.
            let normalize = |ty: &Type| {
                let qualified = type_system::qualify_type_names(ty, expr_ctx.imported_type_names);
                expand_interface_global_aliases(&qualified, aliases)
            };
            if (revealed_expected != expected_return || revealed_inferred != inferred_expanded)
                && unify_return_type(
                    &normalize(&revealed_expected),
                    &normalize(&revealed_inferred),
                    &mut subst,
                )
                .is_ok()
            {
                binding_type_observations::record(&clause.patterns, &locals, &subst);
                binding_types.finish(&subst);
                clause_patterns.push((clause.patterns.clone(), span, clause.guard.is_some()));
                continue;
            }
            if expected_syntax_opaque_constructor_return_matches(
                &clause.body,
                &expected_return,
                &locals,
                expr_ctx,
                &mut subst,
            ) {
                binding_type_observations::record(&clause.patterns, &locals, &subst);
                binding_types.finish(&subst);
                clause_patterns.push((clause.patterns.clone(), span, clause.guard.is_some()));
                continue;
            }
            diagnostics.push(Diagnostic {
                span,
                message,
                severity: DiagSeverity::Error,
            });
        } else if !open_parameters.is_empty() {
            let mut independent = HashSet::new();
            if !open_parameters.iter().all(|&id| {
                matches!(apply_subst(&Type::Var(id), &subst), Type::Var(other) if independent.insert(other))
            }) {
                diagnostics.push(Diagnostic {
                    span,
                    message: format!(
                        "return type of {callable_name} cannot specialize its generic parameters: expected {} found {}",
                        pretty_type(&expected_return), pretty_type(&inferred_expanded)
                    ),
                    severity: DiagSeverity::Error,
                });
            }
        }

        binding_type_observations::record(&clause.patterns, &locals, &subst);
        binding_types.finish(&subst);
        clause_patterns.push((clause.patterns.clone(), span, clause.guard.is_some()));
    }

    for (patterns, _, _) in &mut clause_patterns {
        for pattern in patterns {
            resolve_coverage_pattern(pattern, expr_ctx);
        }
    }
    check_syntax_function_clause_exhaustiveness(
        callable_name,
        params.first().map(|param| param.annotation.text.as_str()),
        params.len(),
        alias_names,
        &clause_patterns,
        aliases,
        diagnostics,
    );
}
