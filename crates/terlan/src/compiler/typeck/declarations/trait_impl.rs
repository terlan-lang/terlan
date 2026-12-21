use super::*;

/// Resolve inherited methods once for body checking and purity enforcement.
pub(super) fn implemented_method(
    expr_ctx: &ExprInferContext,
    trait_ref: &str,
    method_name: &str,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) -> Option<TraitMethodSignature> {
    let target = parse_trait_instance_from_text(trait_ref)?;
    collect_trait_methods_with_inheritance(
        expr_ctx.trait_signatures,
        &target.name,
        inheritance_cache,
        &mut HashSet::new(),
    )
    .and_then(|methods| methods.get(method_name).cloned())
}

/// Shared type and effect environment for explicit impl method checking.
pub(super) struct TraitImplCheckContext<'a> {
    pub(super) alias_names: &'a HashSet<String>,
    pub(super) aliases: &'a HashMap<String, TypeAlias>,
    pub(super) imported_type_names: &'a HashMap<String, QualifiedTypeName>,
    pub(super) imported_type_aliases: &'a HashMap<String, TypeAlias>,
    pub(super) local_aliases: &'a HashMap<String, TypeAlias>,
    pub(super) expr_ctx: &'a ExprInferContext<'a>,
    pub(super) effectful_local_calls: &'a HashSet<(String, usize)>,
    pub(super) conditional_local_calls: &'a HashSet<(String, usize)>,
    pub(super) effectful_imported_calls: &'a ImportedEffectFacts,
}

/// Checks bodies and signatures owned by one explicit trait implementation.
pub(super) fn check_trait_impl_methods(
    trait_ref: &SyntaxTypeOutput,
    generic_params: &[String],
    methods: &[SyntaxImplMethodOutput],
    ctx: &TraitImplCheckContext<'_>,
    trait_inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for method in methods {
        let contract = implemented_method(
            ctx.expr_ctx,
            &trait_ref.text,
            &method.name,
            trait_inheritance_cache,
        );
        let requires_trait_purity = contract.as_ref().is_some_and(|method| method.pure);
        // A body checked in an implementation can call the inherited
        // methods of that very instance. Keep the instance local to this
        // clause, so unrelated receivers cannot select it by method name.
        let mut bounds = method.generic_bounds.clone();
        let head = trait_ref.text.split('[').next().unwrap_or_default().trim();
        if method.has_receiver
            && ctx
                .expr_ctx
                .trait_signatures
                .get(head)
                .is_some_and(|signature| {
                    !signature.super_traits.is_empty()
                        && crate::terlan_hir::first_order_trait(&signature.type_params)
                })
        {
            bounds.push(trait_ref.text.clone());
        }
        let mut parameters = generic_params.to_vec();
        if let Some(signature) = contract {
            parameters.extend(interface_contract::syntax_method_parameters(
                &signature.generic_params,
                signature.receiver_annotation(),
                method,
                generic_params,
                ctx.alias_names,
            ));
        } else {
            parameters.extend(method.generic_params.iter().cloned());
        }
        let (_, receiver_command, internal_return) = implementation_receiver(method);
        let Some((scheme, binders)) = function_decl_with_binders(
            &method
                .params
                .iter()
                .map(|param| param.annotation.text.clone())
                .collect::<Vec<_>>(),
            internal_return,
            &parameters,
            &bounds,
            TypeResolutionEnvironment {
                alias_names: ctx.alias_names,
                imported_type_names: ctx.imported_type_names,
                imported_type_aliases: ctx.imported_type_aliases,
                local_aliases: ctx.local_aliases,
            },
        ) else {
            diagnostics.push(Diagnostic {
                span: method.span.into(),
                message: format!("invalid type signature for impl method {}", method.name),
                severity: DiagSeverity::Error,
            });
            continue;
        };

        check_callable_alias_implications(
            &method.params,
            &method.return_type,
            &parameters,
            &scheme.bounds,
            ctx.alias_names,
            ctx.expr_ctx,
            diagnostics,
        );
        check_syntax_param_defaults(
            &method.params,
            &scheme.params,
            ctx.aliases,
            ctx.expr_ctx,
            diagnostics,
        );
        check_syntax_callable_clauses(
            CallableDeclaration {
                label: &format!("impl method {}", method.name),
                receiver_command,
                name: &method.name,
                params: &method.params,
                clauses: &method.clauses,
                scheme: &scheme,
                binders: &binders,
                fallback_span: method.span.into(),
                requires_pure_body: requires_trait_purity,
                requires_trait_purity,
            },
            CallableCheckEnvironment {
                alias_names: ctx.alias_names,
                aliases: ctx.aliases,
                expr_ctx: ctx.expr_ctx,
                effectful_local_calls: ctx.effectful_local_calls,
                conditional_local_calls: ctx.conditional_local_calls,
                imported_effects: ctx.effectful_imported_calls,
            },
            diagnostics,
        );
    }
}
