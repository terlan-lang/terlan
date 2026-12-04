use super::super::expression::{
    expression_has_effects_with_call_facts, qualified_constrained_methods, EffectfulCallFacts,
};
use super::*;
use crate::terlan_hir::FunctionSignature;

/// Imported calls that lack an explicit purity proof.
pub(super) struct ImportedEffectFacts {
    pub(super) selected: HashSet<(String, usize)>,
    pub(super) qualified: HashSet<(String, String, usize)>,
    pub(super) receiver_methods: HashSet<(String, usize)>,
    pub(super) trait_calls: HashSet<(String, String, usize)>,
    pub(super) trait_receiver_calls: HashSet<(String, usize)>,
    pub(super) module_aliases: HashSet<String>,
}

/// Collects local functions whose bodies contain structural effects.
///
/// Inputs:
/// - `module`: syntax-output module being typechecked.
/// - `function_signatures`: parsed local callable parameter types.
/// - `aliases`: visible aliases used to recognize named function types.
/// - `templates`: local template declarations visible to function bodies.
/// - `effectful_imported_calls`: selected imported calls without purity proof.
///
/// Output:
/// - Function name/arity pairs for ordinary functions with at least one guard
///   or body that directly performs an effect or reaches an effectful call.
///
/// Transformation:
/// - Computes a fixed point over same-module calls so declaration order and
///   recursive call components cannot hide imported or structural effects.
pub(super) fn collect_effectful_local_calls(
    module: &SyntaxModuleOutput,
    function_signatures: &HashMap<(String, usize), Vec<FunctionScheme>>,
    aliases: &HashMap<String, TypeAlias>,
    expr_ctx: &ExprInferContext<'_>,
    imported_effects: &ImportedEffectFacts,
    conditional_local_calls: &HashSet<(String, usize)>,
) -> HashSet<(String, usize)> {
    let no_effectful_locals = HashSet::new();
    let mut effectful = module
        .declarations
        .iter()
        .filter_map(|declaration| {
            let SyntaxDeclarationPayload::Function {
                name,
                params,
                clauses,
                ..
            } = &declaration.payload
            else {
                return None;
            };
            let identity = (name.clone(), params.len());
            if crate::compiler::native_bindings::declaration_operation(
                &module.module_name,
                declaration,
            )
            .is_some()
            {
                return Some(identity);
            }
            let function_values =
                function_value_param_names(params, function_signatures.get(&identity), aliases);
            let scheme = function_signatures
                .get(&identity)
                .and_then(|values| values.first());
            clauses
                .iter()
                .any(|clause| {
                    clause_has_effects(
                        clause,
                        ClauseEffectContext {
                            scheme,
                            aliases,
                            expr_ctx,
                            effectful_local_calls: &no_effectful_locals,
                            function_values: &function_values,
                            imported_effects,
                            conditional_local_calls,
                            conditionally_pure: conditional_local_calls.contains(&identity),
                        },
                    )
                })
                .then_some(identity)
        })
        .collect::<HashSet<_>>();

    loop {
        let mut changed = false;
        for declaration in &module.declarations {
            let SyntaxDeclarationPayload::Function {
                name,
                params,
                clauses,
                ..
            } = &declaration.payload
            else {
                continue;
            };
            let identity = (name.clone(), params.len());
            if effectful.contains(&identity) {
                continue;
            }
            let function_values =
                function_value_param_names(params, function_signatures.get(&identity), aliases);
            let scheme = function_signatures
                .get(&identity)
                .and_then(|values| values.first());
            if clauses.iter().any(|clause| {
                clause_has_effects(
                    clause,
                    ClauseEffectContext {
                        scheme,
                        aliases,
                        expr_ctx,
                        effectful_local_calls: &effectful,
                        function_values: &function_values,
                        imported_effects,
                        conditional_local_calls,
                        conditionally_pure: conditional_local_calls.contains(&identity),
                    },
                )
            }) {
                changed |= effectful.insert(identity);
            }
        }
        if !changed {
            return effectful;
        }
    }
}

struct ClauseEffectContext<'a, 'ctx> {
    scheme: Option<&'a FunctionScheme>,
    aliases: &'a HashMap<String, TypeAlias>,
    expr_ctx: &'a ExprInferContext<'ctx>,
    effectful_local_calls: &'a HashSet<(String, usize)>,
    function_values: &'a HashSet<String>,
    imported_effects: &'a ImportedEffectFacts,
    conditional_local_calls: &'a HashSet<(String, usize)>,
    conditionally_pure: bool,
}

fn clause_has_effects(
    clause: &SyntaxFunctionClauseOutput,
    context: ClauseEffectContext<'_, '_>,
) -> bool {
    let ClauseEffectContext {
        scheme,
        aliases,
        expr_ctx,
        effectful_local_calls,
        function_values,
        imported_effects,
        conditional_local_calls,
        conditionally_pure,
    } = context;
    let mut facts = effectful_call_facts(
        effectful_local_calls,
        conditional_local_calls,
        imported_effects,
    );
    if conditionally_pure {
        facts.conditional_function_values = Some(function_values);
    } else {
        facts.function_values = Some(function_values);
    }
    let mut local_expr_ctx = *expr_ctx;
    local_expr_ctx.effectful_calls = facts;
    let mut proven_pure_receiver_calls = Vec::new();
    if let Some(scheme) = scheme {
        let instantiated = instantiate_function_scheme(scheme);
        let mut locals = HashMap::new();
        let mut subst = HashMap::new();
        for (pattern, parameter) in clause.patterns.iter().zip(instantiated.params.iter()) {
            let _ = check_syntax_pattern(
                pattern,
                &expand_type_aliases(parameter, aliases),
                aliases,
                Some(expr_ctx),
                &mut locals,
                &mut subst,
            );
        }
        if let Some(guard) = clause.guard.as_ref() {
            collect_proven_pure_receiver_calls(
                guard,
                &locals,
                &local_expr_ctx,
                &subst,
                &mut proven_pure_receiver_calls,
            );
        }
        collect_proven_pure_receiver_calls(
            &clause.body,
            &locals,
            &local_expr_ctx,
            &subst,
            &mut proven_pure_receiver_calls,
        );
        facts.proven_pure_receiver_calls = Some(&proven_pure_receiver_calls);
    }
    clause.guard.as_ref().is_some_and(|guard| {
        expression_has_effects_with_call_facts(guard, expr_ctx.templates, &facts)
    }) || expression_has_effects_with_call_facts(&clause.body, expr_ctx.templates, &facts)
}

/// Collects parameters whose declared type is an invokable function value.
fn function_value_param_names(
    params: &[SyntaxParamOutput],
    schemes: Option<&Vec<FunctionScheme>>,
    aliases: &HashMap<String, TypeAlias>,
) -> HashSet<String> {
    params
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            schemes.is_some_and(|schemes| {
                schemes.iter().any(|scheme| {
                    scheme.params.get(*index).is_some_and(|param| {
                        matches!(
                            expand_type_aliases(param, aliases),
                            Type::Function { .. } | Type::Callable { .. }
                        )
                    })
                })
            })
        })
        .map(|(_, param)| param.name.clone())
        .collect()
}

pub(super) fn effectful_call_facts<'a>(
    local: &'a HashSet<(String, usize)>,
    conditional_local: &'a HashSet<(String, usize)>,
    imported: &'a ImportedEffectFacts,
) -> EffectfulCallFacts<'a> {
    EffectfulCallFacts {
        local: Some(local),
        conditional_local: Some(conditional_local),
        function_values: None,
        conditional_function_values: None,
        imported: Some(&imported.selected),
        qualified: Some(&imported.qualified),
        imported_receiver: Some(&imported.receiver_methods),
        trait_qualified: Some(&imported.trait_calls),
        trait_receiver: Some(&imported.trait_receiver_calls),
        module_aliases: Some(&imported.module_aliases),
        proven_pure_receiver_calls: None,
    }
}

pub(super) fn collect_conditional_pure_local_calls(
    module: &SyntaxModuleOutput,
    function_signatures: &HashMap<(String, usize), Vec<FunctionScheme>>,
    aliases: &HashMap<String, TypeAlias>,
) -> HashSet<(String, usize)> {
    module
        .declarations
        .iter()
        .filter(|declaration| declaration_has_marker_annotation(declaration, &["pure"]))
        .filter_map(|declaration| {
            let SyntaxDeclarationPayload::Function { name, params, .. } = &declaration.payload
            else {
                return None;
            };
            let identity = (name.clone(), params.len());
            function_signatures
                .get(&identity)
                .is_some_and(|schemes| {
                    schemes.iter().any(|scheme| {
                        scheme.params.iter().any(|parameter| {
                            matches!(
                                expand_type_aliases(parameter, aliases),
                                Type::Function { .. } | Type::Callable { .. }
                            )
                        })
                    })
                })
                .then_some(identity)
        })
        .collect()
}

/// Collects selected imported calls lacking an explicit purity proof.
///
/// Inputs:
/// - `expr_ctx`: expression context containing selected import targets and
///   provider interfaces.
///
/// Output:
/// - Local import alias/arity pairs whose matching public provider overloads
///   are not all marked `@pure`.
///
/// Transformation:
/// - Resolves selected import aliases through provider overload metadata.
/// - Treats mixed pure/impure overload sets conservatively as effectful while
///   leaving missing signatures to ordinary import/type diagnostics.
pub(super) fn collect_effectful_imported_calls(expr_ctx: &ExprInferContext) -> ImportedEffectFacts {
    let constrained = expr_ctx
        .interface_map
        .keys()
        .filter_map(|module| {
            let methods = qualified_constrained_methods(module, expr_ctx)?;
            Some((module.as_str(), methods))
        })
        .collect::<HashMap<_, _>>();
    let mut selected = HashSet::new();
    for (local_name, targets) in expr_ctx.function_imports {
        for target in targets {
            let Some(interface) = expr_ctx.interface_map.get(&target.module) else {
                continue;
            };
            for ((function_name, arity), signatures) in &interface.function_overloads {
                if function_name == &target.function && signatures_have_unproven_purity(signatures)
                {
                    selected.insert((local_name.clone(), *arity));
                }
            }
            if constrained
                .get(target.module.as_str())
                .is_some_and(|methods| methods.contains(&target.function))
            {
                selected.insert((local_name.clone(), 2));
            }
        }
    }

    let mut qualified = HashSet::new();
    for (module, methods) in &constrained {
        qualified.extend(
            methods
                .iter()
                .map(|method| (module.to_string(), method.clone(), 2)),
        );
    }
    for (module_alias, resolved_module) in expr_ctx.module_aliases {
        let Some(interface) = expr_ctx.interface_map.get(resolved_module) else {
            continue;
        };
        for ((function_name, arity), signatures) in &interface.function_overloads {
            if signatures_have_unproven_purity(signatures) {
                qualified.insert((module_alias.clone(), function_name.clone(), *arity));
            }
        }
        if let Some(methods) = constrained.get(resolved_module.as_str()) {
            qualified.extend(
                methods
                    .iter()
                    .map(|method| (module_alias.clone(), method.clone(), 2)),
            );
        }
    }

    let mut receiver_methods = expr_ctx
        .interface_map
        .values()
        .flat_map(|interface| interface.function_overloads.values())
        .flat_map(|signatures| signatures.iter())
        .filter(|signature| {
            signature.public
                && signature.receiver_method
                && (!signature.pure
                    || signature
                        .params
                        .iter()
                        .skip(1)
                        .any(|parameter| parameter.annotation.contains("->")))
        })
        .filter_map(|signature| {
            signature
                .params
                .len()
                .checked_sub(1)
                .map(|arity| (signature.name.clone(), arity))
        })
        .collect::<HashSet<_>>();
    if let Ok(registry) = crate::support::js_binding_registry::registry() {
        receiver_methods.extend(
            expr_ctx
                .interface_map
                .keys()
                .flat_map(|module| registry.projected_receiver_methods(module)),
        );
    }
    let mut trait_calls = HashSet::new();
    let mut trait_receiver_calls = HashSet::new();
    let mut inheritance_cache = HashMap::new();
    for trait_name in expr_ctx.trait_signatures.keys() {
        let methods = collect_trait_methods_with_inheritance(
            expr_ctx.trait_signatures,
            trait_name,
            &mut inheritance_cache,
            &mut HashSet::new(),
        )
        .unwrap_or_default();
        for (method_name, method) in methods {
            if method.pure {
                continue;
            }
            trait_calls.insert((trait_name.clone(), method_name.clone(), method.params.len()));
            if let Some(arity) = method.params.len().checked_sub(1) {
                if !expr_ctx
                    .receiver_methods
                    .contains_key(&(method_name.clone(), arity))
                {
                    trait_receiver_calls.insert((method_name, arity));
                }
            }
        }
    }

    ImportedEffectFacts {
        selected,
        qualified,
        receiver_methods,
        trait_calls,
        trait_receiver_calls,
        module_aliases: expr_ctx.module_aliases.keys().cloned().collect(),
    }
}

fn signatures_have_unproven_purity(signatures: &[FunctionSignature]) -> bool {
    signatures.iter().any(|signature| {
        signature.public
            && (!signature.pure
                || signature
                    .params
                    .iter()
                    .any(|parameter| parameter.annotation.contains("->")))
    })
}

/// Reports whether the implemented trait method requires a proven-pure body.
pub(super) fn trait_method_requires_pure_body(
    expr_ctx: &ExprInferContext,
    trait_ref: &str,
    method_name: &str,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) -> bool {
    let Some(target) = parse_trait_instance_from_text(trait_ref) else {
        return false;
    };
    collect_trait_methods_with_inheritance(
        expr_ctx.trait_signatures,
        &target.name,
        inheritance_cache,
        &mut HashSet::new(),
    )
    .and_then(|methods| methods.get(method_name).cloned())
    .is_some_and(|method| method.pure)
}

/// Reports whether any declared receiver trait requires this method to be pure.
pub(super) fn receiver_method_requires_pure_body(
    module: &SyntaxModuleOutput,
    expr_ctx: &ExprInferContext,
    receiver_type: &str,
    method_name: &str,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
) -> bool {
    let receiver_name = parse_trait_instance_from_text(receiver_type)
        .map(|instance| instance.name)
        .unwrap_or_else(|| receiver_type.to_string());
    module.declarations.iter().any(|declaration| {
        let Some((type_name, _type_params, implements)) = syntax_declared_implements(declaration)
        else {
            return false;
        };
        type_name == receiver_name
            && implements.iter().any(|trait_ref| {
                trait_method_requires_pure_body(
                    expr_ctx,
                    &trait_ref.text,
                    method_name,
                    inheritance_cache,
                )
            })
    })
}
