mod alias_implications;
mod default_values;
use default_values::is_compile_time_default_expr;
mod atom_aliases;
pub(crate) use atom_aliases::check as check_public_atom_aliases;
mod purity;
mod trait_impl;

use self::alias_implications::{
    check_callable_alias_implications, check_non_callable_alias_implications,
};
use self::purity::{
    collect_conditional_pure_local_calls, collect_effectful_imported_calls,
    collect_effectful_local_calls, effectful_call_facts, receiver_method_requires_pure_body,
    ImportedEffectFacts,
};
use self::trait_impl::{check_trait_impl_methods, TraitImplCheckContext};
use super::expression::{
    check_clause_guard_purity, check_pure_expression_effects_with_call_facts,
    refine_by_syntax_guard,
};
use super::*;

#[path = "declarations/exhaustiveness.rs"]
mod exhaustiveness;
use crate::terlan_syntax::SyntaxConstructorClauseOutput;
use exhaustiveness::check_syntax_function_clause_exhaustiveness;

/// Module-wide signatures, aliases, and expression context for declarations.
pub(super) struct SyntaxDeclarationCheckEnvironment<'a> {
    pub(super) function_signatures: &'a HashMap<(String, usize), Vec<FunctionScheme>>,
    pub(super) constructor_signatures: &'a HashMap<String, Vec<ConstructorScheme>>,
    pub(super) alias_names: &'a HashSet<String>,
    pub(super) aliases: &'a HashMap<String, TypeAlias>,
    pub(super) imported_type_names: &'a HashMap<String, QualifiedTypeName>,
    pub(super) imported_type_aliases: &'a HashMap<String, TypeAlias>,
    pub(super) local_aliases: &'a HashMap<String, TypeAlias>,
    pub(super) expr_ctx: &'a ExprInferContext<'a>,
}

/// Checks every function-like declaration against the shared module environment.
pub(super) fn check_syntax_module_functions(
    module: &SyntaxModuleOutput,
    environment: SyntaxDeclarationCheckEnvironment<'_>,
) -> Vec<Diagnostic> {
    let mut timings = super::phase_timings::TypeCheckTimings::new();
    let SyntaxDeclarationCheckEnvironment {
        function_signatures,
        constructor_signatures,
        alias_names,
        aliases,
        imported_type_names,
        imported_type_aliases,
        local_aliases,
        expr_ctx,
    } = environment;
    let mut diagnostics = atom_aliases::check(module, expr_ctx.interface_map);
    let effectful_imported_calls = collect_effectful_imported_calls(expr_ctx);
    timings.mark("effectful-imports");
    let conditional_local_calls =
        collect_conditional_pure_local_calls(module, function_signatures, aliases);
    let effectful_local_calls = collect_effectful_local_calls(
        module,
        function_signatures,
        aliases,
        expr_ctx,
        &effectful_imported_calls,
        &conditional_local_calls,
    );
    timings.mark("effectful-locals");
    let mut trait_inheritance_cache = HashMap::new();
    for declaration in &module.declarations {
        if is_compiler_intrinsic_declaration(declaration) {
            continue;
        }
        let native_operation = crate::compiler::native_bindings::declaration_operation(
            &module.module_name,
            declaration,
        );
        if let Some(operation) = &native_operation {
            check_native_declaration(module, declaration, operation, &mut diagnostics);
        }

        check_non_callable_alias_implications(declaration, alias_names, expr_ctx, &mut diagnostics);

        match &declaration.payload {
            SyntaxDeclarationPayload::Function {
                name,
                generic_params,
                params,
                return_type,
                clauses,
                generic_bounds,
                ..
            } => {
                let key = (name.clone(), params.len());
                let schemes = match function_signatures.get(&key) {
                    Some(schemes) => schemes,
                    None => {
                        diagnostics.push(Diagnostic {
                            span: declaration.span.into(),
                            message: format!(
                                "invalid type signature for function {} / {}",
                                name,
                                params.len()
                            ),
                            severity: DiagSeverity::Error,
                        });
                        continue;
                    }
                };
                let Some((scheme, binders)) = function_decl_with_binders(
                    &params
                        .iter()
                        .map(|param| param.annotation.text.clone())
                        .collect::<Vec<_>>(),
                    &return_type.text,
                    generic_params,
                    generic_bounds,
                    TypeResolutionEnvironment {
                        alias_names,
                        imported_type_names,
                        imported_type_aliases,
                        local_aliases,
                    },
                ) else {
                    diagnostics.push(Diagnostic {
                        span: declaration.span.into(),
                        message: format!("invalid type signature for function {name}"),
                        severity: DiagSeverity::Error,
                    });
                    continue;
                };
                let scheme = schemes
                    .iter()
                    .find(|candidate| {
                        candidate.params == scheme.params
                            && candidate.ret == scheme.ret
                            && candidate.bounds.len() == scheme.bounds.len()
                    })
                    .cloned()
                    .unwrap_or(scheme);

                check_callable_alias_implications(
                    params,
                    return_type,
                    generic_params,
                    &scheme.bounds,
                    alias_names,
                    expr_ctx,
                    &mut diagnostics,
                );

                check_syntax_param_defaults(
                    params,
                    &scheme.params,
                    aliases,
                    expr_ctx,
                    &mut diagnostics,
                );
                if (module.source_kind == crate::terlan_syntax::SyntaxSourceKind::Interface
                    || native_operation.is_some())
                    && clauses.is_empty()
                {
                    continue;
                }
                check_syntax_callable_clauses(
                    CallableDeclaration {
                        label: &format!("function {}", name),
                        name,
                        params,
                        clauses,
                        scheme: &scheme,
                        binders: &binders,
                        fallback_span: declaration.span.into(),
                        requires_pure_body: declaration_has_marker_annotation(
                            declaration,
                            &["pure"],
                        ),
                        requires_trait_purity: false,
                    },
                    CallableCheckEnvironment {
                        alias_names,
                        aliases,
                        expr_ctx,
                        effectful_local_calls: &effectful_local_calls,
                        conditional_local_calls: &conditional_local_calls,
                        imported_effects: &effectful_imported_calls,
                    },
                    &mut diagnostics,
                );
            }
            SyntaxDeclarationPayload::TraitImpl {
                trait_ref,
                generic_params,
                methods,
                ..
            } => {
                if module.source_kind == crate::terlan_syntax::SyntaxSourceKind::Interface {
                    continue;
                }
                check_trait_impl_methods(
                    trait_ref,
                    generic_params,
                    methods,
                    &TraitImplCheckContext {
                        alias_names,
                        aliases,
                        imported_type_names,
                        imported_type_aliases,
                        local_aliases,
                        expr_ctx,
                        effectful_local_calls: &effectful_local_calls,
                        conditional_local_calls: &conditional_local_calls,
                        effectful_imported_calls: &effectful_imported_calls,
                    },
                    &mut trait_inheritance_cache,
                    &mut diagnostics,
                );
            }
            SyntaxDeclarationPayload::Method {
                receiver,
                name,
                generic_params,
                params,
                return_type,
                clauses,
                generic_bounds,
                ..
            } => {
                let requires_trait_purity = receiver_method_requires_pure_body(
                    module,
                    expr_ctx,
                    &receiver.annotation.text,
                    name,
                    &mut trait_inheritance_cache,
                );
                let mut receiver_first_params = Vec::with_capacity(params.len() + 1);
                receiver_first_params.push(receiver.as_ref().clone());
                receiver_first_params.extend(params.iter().cloned());
                let parameters = super::interface_contract::callable_parameters(
                    Some(&receiver.annotation.text),
                    alias_names,
                    generic_params,
                );
                let Some((scheme, binders)) = function_decl_with_binders(
                    &receiver_first_params
                        .iter()
                        .map(|param| param.annotation.text.clone())
                        .collect::<Vec<_>>(),
                    mutable_receiver_internal_return_type(receiver, return_type),
                    &parameters,
                    generic_bounds,
                    TypeResolutionEnvironment {
                        alias_names,
                        imported_type_names,
                        imported_type_aliases,
                        local_aliases,
                    },
                ) else {
                    diagnostics.push(Diagnostic {
                        span: declaration.span.into(),
                        message: format!("invalid type signature for receiver method {name}"),
                        severity: DiagSeverity::Error,
                    });
                    continue;
                };

                check_callable_alias_implications(
                    &receiver_first_params,
                    return_type,
                    generic_params,
                    &scheme.bounds,
                    alias_names,
                    expr_ctx,
                    &mut diagnostics,
                );

                check_syntax_param_defaults(
                    &receiver_first_params,
                    &scheme.params,
                    aliases,
                    expr_ctx,
                    &mut diagnostics,
                );
                if (module.source_kind == crate::terlan_syntax::SyntaxSourceKind::Interface
                    || native_operation.is_some())
                    && clauses.is_empty()
                {
                    continue;
                }
                check_syntax_callable_clauses(
                    CallableDeclaration {
                        label: &format!("receiver method {}", name),
                        name,
                        params: &receiver_first_params,
                        clauses: &receiver_method_clauses_with_bindings(receiver, params, clauses),
                        scheme: &scheme,
                        binders: &binders,
                        fallback_span: declaration.span.into(),
                        requires_pure_body: declaration_has_marker_annotation(
                            declaration,
                            &["pure"],
                        ) || requires_trait_purity,
                        requires_trait_purity,
                    },
                    CallableCheckEnvironment {
                        alias_names,
                        aliases,
                        expr_ctx,
                        effectful_local_calls: &effectful_local_calls,
                        conditional_local_calls: &conditional_local_calls,
                        imported_effects: &effectful_imported_calls,
                    },
                    &mut diagnostics,
                );
            }
            SyntaxDeclarationPayload::Trait { methods, .. } => {
                for method in methods {
                    let Some(scheme) = function_decl_to_scheme(
                        &method
                            .params
                            .iter()
                            .map(|param| param.annotation.text.clone())
                            .collect::<Vec<_>>(),
                        &method.return_type.text,
                        &Vec::new(),
                        &method.generic_bounds,
                        TypeResolutionEnvironment {
                            alias_names,
                            imported_type_names,
                            imported_type_aliases,
                            local_aliases,
                        },
                    ) else {
                        diagnostics.push(Diagnostic {
                            span: method.span.into(),
                            message: format!(
                                "invalid type signature for trait method {}",
                                method.name
                            ),
                            severity: DiagSeverity::Error,
                        });
                        continue;
                    };
                    check_syntax_param_defaults(
                        &method.params,
                        &scheme.params,
                        aliases,
                        expr_ctx,
                        &mut diagnostics,
                    );
                    if method.is_pure {
                        if let Some(default_body) = &method.default_body {
                            let facts = effectful_call_facts(
                                &effectful_local_calls,
                                &conditional_local_calls,
                                &effectful_imported_calls,
                            );
                            let mut errors = Vec::new();
                            check_pure_expression_effects_with_call_facts(
                                default_body,
                                &format!(
                                    "trait default method {} required pure by its contract",
                                    method.name
                                ),
                                expr_ctx.templates,
                                &facts,
                                &mut errors,
                            );
                            diagnostics.extend(errors.into_iter().map(|error| {
                                expression_error_to_diagnostic(error, method.span.into())
                            }));
                        }
                    }
                }
            }
            SyntaxDeclarationPayload::Constructor { name, clauses, .. } => {
                let Some(schemes) = constructor_signatures.get(name) else {
                    diagnostics.push(Diagnostic {
                        span: declaration.span.into(),
                        message: format!("missing type signature for constructor {}", name),
                        severity: DiagSeverity::Error,
                    });
                    continue;
                };
                check_syntax_constructor_clauses(
                    name,
                    clauses,
                    schemes,
                    aliases,
                    expr_ctx,
                    &mut diagnostics,
                );
            }
            _ => {}
        }
    }
    timings.mark("declarations");
    diagnostics
}

/// Rejects non-constant defaults and checks each constant against its parameter type.
fn check_syntax_param_defaults(
    params: &[SyntaxParamOutput],
    expected_types: &[Type],
    aliases: &HashMap<String, TypeAlias>,
    expr_ctx: &ExprInferContext,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if !params.iter().any(|param| param.default.is_some()) {
        return;
    }
    let parameter_names = params.iter().map(|param| param.name.as_str()).collect();
    for (param, expected_type) in params.iter().zip(expected_types.iter()) {
        let Some(default_expr) = &param.default else {
            continue;
        };
        check_syntax_default_expr_against_type(
            &param.name,
            default_expr,
            expected_type,
            aliases,
            expr_ctx,
            &parameter_names,
            diagnostics,
        );
    }
}

/// Only the constructor body and its helpers bind implicit witnesses. The
/// owner and its explicit type-argument list are shared by all clauses.
pub(super) fn constructor_binders(
    owner: &[String],
    clause: &SyntaxConstructorClauseOutput,
) -> Vec<String> {
    let mut binders = owner.to_vec();
    for (index, _) in &clause.parameter_bounds {
        let witness = &clause.params[*index].annotation.text;
        if !binders.contains(witness) {
            binders.push(witness.clone());
        }
    }
    binders
}

/// Checks explicit constructor clause bodies.
///
/// Inputs:
/// - `constructor_name`: target type named by the constructor declaration.
/// - `clauses`: syntax-output constructor clauses.
/// - `schemes`: parsed constructor schemes aligned with `clauses`.
/// - `aliases`: visible aliases for expected/inferred comparison.
/// - `expr_ctx`: module-wide expression inference context.
/// - `diagnostics`: output diagnostic buffer.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Builds local bindings from constructor parameters, marks the constructor
///   target as active for internal struct initialization, infers each body, and
///   unifies it with the clause return type.
fn check_syntax_constructor_clauses(
    constructor_name: &str,
    clauses: &[SyntaxConstructorClauseOutput],
    schemes: &[ConstructorScheme],
    aliases: &HashMap<String, TypeAlias>,
    expr_ctx: &ExprInferContext,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for (clause, scheme) in clauses.iter().zip(schemes.iter()) {
        let span = clause.span.into();
        let mut subst = HashMap::new();
        let mut locals = HashMap::new();
        let mut fixed_param_index = 0usize;

        for param in &clause.params {
            let ty = if param.is_varargs {
                scheme
                    .vararg
                    .as_ref()
                    .map(|item| Type::List(Box::new(item.clone())))
                    .unwrap_or(Type::Dynamic)
            } else {
                let ty = scheme
                    .fixed_params
                    .get(fixed_param_index)
                    .cloned()
                    .unwrap_or(Type::Dynamic);
                fixed_param_index += 1;
                ty
            };
            locals.insert(param.name.clone(), ty);
        }

        let mut constructor_expr_ctx =
            expr_ctx_with_current_constructor(expr_ctx, constructor_name);
        // Even a zero-argument constructor can mention its owner parameters
        // in a nested explicit type argument, e.g. List[(T) -> Bool]().
        let names = constructor_binders(&scheme.generic_params, clause)
            .iter()
            .map(|name| normalize_type_param_name(name))
            .collect::<Vec<_>>();
        let parameters = names
            .iter()
            .map(String::as_str)
            .enumerate()
            .collect::<HashMap<_, _>>();
        constructor_expr_ctx.current_type_parameters = &parameters;
        constructor_expr_ctx.rigid_type_parameters = &parameters;
        constructor_expr_ctx = constructor_expr_ctx.with_type_var_floor(parameters.len());
        constructor_expr_ctx.current_bounds = &scheme.bounds;
        let mut local_errors = Vec::new();
        let expected_return = expand_resolved_aliases(&scheme.ret, aliases);
        let results = checked_receiver_calls::result_scope();
        let inferred = infer_syntax_expr_in_context(
            &clause.body,
            Some(&expected_return),
            &locals,
            &constructor_expr_ctx,
            &mut subst,
            &mut local_errors,
        );

        for error in local_errors {
            diagnostics.push(expression_error_to_diagnostic(error, span));
        }

        let inferred_expanded = expand_resolved_aliases(&inferred, aliases);
        if let Err(message) = unify_return_type(&expected_return, &inferred_expanded, &mut subst)
            .and_then(|()| check_parameter_independence(&parameters, &subst))
        {
            diagnostics.push(Diagnostic {
                span,
                message: format!("constructor `{}` body {}", constructor_name, message),
                severity: DiagSeverity::Error,
            });
        } else {
            results.finish(&subst, &parameters);
        }
    }
}

/// Checks default parameter expressions for constructor declarations.
///
/// Inputs:
/// - `module`: syntax-output module containing constructor declarations.
/// - `constructor_signatures`: parsed constructor schemes by constructor name.
/// - `aliases`: visible type aliases used when comparing inferred defaults.
/// - `expr_ctx`: expression inference context for primitive and literal rules.
///
/// Output:
/// - Diagnostics for dynamic or type-mismatched constructor defaults.
///
/// Transformation:
/// - Aligns constructor clauses with their collected schemes, then delegates
///   each non-vararg default expression to the same constant/type checker used
///   for ordinary callable defaults.
pub(super) fn check_syntax_constructor_param_defaults(
    module: &SyntaxModuleOutput,
    constructor_signatures: &HashMap<String, Vec<ConstructorScheme>>,
    aliases: &HashMap<String, TypeAlias>,
    expr_ctx: &ExprInferContext,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Constructor { name, clauses, .. } = &declaration.payload
        else {
            continue;
        };
        let Some(schemes) = constructor_signatures.get(name) else {
            continue;
        };

        for (clause, scheme) in clauses.iter().zip(schemes.iter()) {
            if !clause.params.iter().any(|param| param.default.is_some()) {
                continue;
            }
            let parameter_names = clause
                .params
                .iter()
                .map(|param| param.name.as_str())
                .collect();
            for (param, expected_type) in clause
                .params
                .iter()
                .filter(|param| !param.is_varargs)
                .zip(scheme.fixed_params.iter())
            {
                let Some(default_expr) = &param.default else {
                    continue;
                };
                check_syntax_constructor_default_expr(
                    param,
                    default_expr,
                    expected_type,
                    aliases,
                    expr_ctx,
                    &parameter_names,
                    &mut diagnostics,
                );
            }
        }
    }

    diagnostics
}

/// Checks one constructor default expression.
///
/// Inputs:
/// - `param`: constructor parameter carrying the diagnostic name.
/// - `default_expr`: default expression attached to the parameter.
/// - `expected_type`: parsed constructor parameter type.
/// - `aliases`, `expr_ctx`, and `diagnostics`: shared typechecking context.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Delegates to the shared default-expression checker while adapting the
///   constructor parameter DTO to a name/default pair.
fn check_syntax_constructor_default_expr(
    param: &SyntaxConstructorParamOutput,
    default_expr: &SyntaxExprOutput,
    expected_type: &Type,
    aliases: &HashMap<String, TypeAlias>,
    expr_ctx: &ExprInferContext,
    parameter_names: &HashSet<&str>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    check_syntax_default_expr_against_type(
        &param.name,
        default_expr,
        expected_type,
        aliases,
        expr_ctx,
        parameter_names,
        diagnostics,
    );
}

/// Checks one default expression against one expected parameter type.
///
/// Inputs:
/// - `param_name`: source parameter name for diagnostics.
/// - `default_expr`: syntax-output default expression.
/// - `expected_type`: parsed expected parameter type.
/// - `aliases`: visible aliases for comparison.
/// - `expr_ctx`: expression inference context.
/// - `diagnostics`: output diagnostic sink.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Enforces the 0.0.5 compile-time-constant restriction, infers the default
///   expression with no local bindings, and unifies it with the expected type.
fn check_syntax_default_expr_against_type(
    param_name: &str,
    default_expr: &SyntaxExprOutput,
    expected_type: &Type,
    aliases: &HashMap<String, TypeAlias>,
    expr_ctx: &ExprInferContext,
    parameter_names: &HashSet<&str>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let span: Span = default_expr.span.into();
    if !is_compile_time_default_expr(default_expr, expr_ctx, parameter_names) {
        diagnostics.push(Diagnostic {
            span,
            message: format!(
                "default value for parameter `{}` must be a compile-time constant",
                param_name
            ),
            severity: DiagSeverity::Error,
        });
        return;
    }

    let mut subst = HashMap::new();
    let mut local_errors = Vec::new();
    let locals = HashMap::new();
    let inferred = infer_syntax_expr(
        default_expr,
        &locals,
        expr_ctx,
        &mut subst,
        &mut local_errors,
    );
    for error in local_errors {
        diagnostics.push(expression_error_to_diagnostic(error, span));
    }

    let expected_expanded = expand_resolved_aliases(expected_type, aliases);
    let inferred_expanded = expand_resolved_aliases(&inferred, aliases);
    if let Err(message) = unify(&expected_expanded, &inferred_expanded, &mut subst) {
        diagnostics.push(Diagnostic {
            span,
            message: format!("default value for parameter `{}` {}", param_name, message),
            severity: DiagSeverity::Error,
        });
    }
}

/// Returns whether a declaration is implemented by a compiler intrinsic.
///
/// Inputs:
/// - `declaration`: syntax-output declaration carrying parsed annotations.
///
/// Output:
/// - `true` when the declaration has `@compiler.intrinsic`.
/// - `false` for ordinary source declarations.
///
/// Transformation:
/// - Reads only the annotation path and ignores annotation payload text so the
///   checker can trust the explicit compiler-provided implementation marker
///   without coupling type checking to backend intrinsic registry parsing.
fn is_compiler_intrinsic_declaration(declaration: &SyntaxDeclarationOutput) -> bool {
    declaration_has_marker_annotation(declaration, &["compiler", "intrinsic"])
}

/// Checks installed native operations without requiring external package
/// providers to be present while their bindings are being generated.
fn check_native_declaration(
    module: &SyntaxModuleOutput,
    declaration: &SyntaxDeclarationOutput,
    operation: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if module.source_kind == crate::terlan_syntax::SyntaxSourceKind::Interface {
        return;
    }
    let Some((_, arity)) = crate::terlan_purity::syntax_declaration_callable_identity(declaration)
    else {
        return;
    };
    let expected = crate::std_native_packages::value_binding(operation)
        .map(|binding| binding.arity)
        .or_else(|| crate::std_native_packages::postgres::operation_arity(operation))
        .or_else(|| crate::runtime::native_boundary::dispatch::operation_arity(operation));
    // VM services and external packages have their own provider catalogs. Only
    // diagnose unknown keys in namespaces inventoried by the Rust std manifest.
    let installed_namespace = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../std/RUST_BACKED_MANIFEST.tsv"
    ))
    .lines()
    .filter(|line| !line.starts_with('#'))
    .filter_map(|line| line.split('\t').nth(3))
    .any(|known| {
        known.rsplit_once('.').map(|(namespace, _)| namespace)
            == operation.rsplit_once('.').map(|(namespace, _)| namespace)
    });
    let message = match expected {
        Some(expected) if arity != expected => Some(format!("native operation `{operation}` expects {expected} parameters, found {arity}")),
        None if installed_namespace && declaration.annotations.iter().any(|annotation| annotation.path == ["compiler", "native"] && annotation.values.is_empty()) => Some(format!("unknown native operation `{operation}`; use an explicit @compiler.native key when the binding name differs")),
        _ => None,
    };
    if let Some(message) = message {
        diagnostics.push(Diagnostic {
            span: declaration.span.into(),
            message,
            severity: DiagSeverity::Error,
        });
    }
}

/// Returns whether a declaration carries one exact marker annotation path.
///
/// Inputs:
/// - `declaration`: syntax-output declaration carrying parsed annotations.
/// - `path`: compiler-known marker annotation path to test.
///
/// Output:
/// - `true` when the declaration has an annotation with exactly `path`.
///
/// Transformation:
/// - Centralizes annotation-path matching for compiler metadata consumed by
///   typechecking so individual checks do not duplicate vector/string logic.
pub(super) fn declaration_has_marker_annotation(
    declaration: &SyntaxDeclarationOutput,
    path: &[&str],
) -> bool {
    declaration.annotations.iter().any(|annotation| {
        annotation.path.len() == path.len()
            && annotation
                .path
                .iter()
                .map(String::as_str)
                .zip(path.iter().copied())
                .all(|(actual, expected)| actual == expected)
    })
}

/// Synthesizes callable patterns for receiver-method body checking.
///
/// Inputs:
/// - `receiver`: receiver parameter declared before the method name.
/// - `params`: ordinary method parameters.
/// - `clauses`: syntax-output method clauses produced by the parser.
///
/// Output:
/// - Owned clause list whose patterns bind the receiver followed by each method
///   parameter, preserving each original body, guard, and span.
///
/// Transformation:
/// - Converts the current single-expression receiver-method declaration shape
///   into the receiver-first function clause shape shared by typechecking and
///   CoreIR lowering. It does not alter syntax output.
pub(super) fn receiver_method_clauses_with_bindings(
    receiver: &SyntaxParamOutput,
    params: &[SyntaxParamOutput],
    clauses: &[SyntaxFunctionClauseOutput],
) -> Vec<SyntaxFunctionClauseOutput> {
    clauses
        .iter()
        .map(|clause| {
            let patterns = std::iter::once(receiver)
                .chain(params.iter())
                .map(|param| SyntaxPatternOutput {
                    expanded_from: Vec::new(),
                    kind: SyntaxPatternKind::Var,
                    arity: 1,
                    text: Some(param.name.clone()),
                    children: Vec::new(),
                    fields: Vec::new(),
                })
                .collect();
            SyntaxFunctionClauseOutput {
                patterns,
                guard: clause.guard.clone(),
                body: clause.body.clone(),
                has_guard: clause.has_guard,
                span: clause.span,
            }
        })
        .collect()
}

/// Selects the internal body-check return type for receiver methods.
///
/// Inputs:
/// - `receiver`: source receiver parameter, including the contextual `mut`
///   marker.
/// - `return_type`: source-visible method return type annotation.
///
/// Output:
/// - Receiver type text for command-style mutable receiver methods declared as
///   returning `Unit`; otherwise the original source return type.
///
/// Transformation:
/// - Models the first P0.2c executable ABI slice: command-style mutable receiver
///   methods expose `Unit` at the source level but must produce the updated
///   receiver value internally so backend lowering has a concrete value to
///   rebind.
pub(super) fn mutable_receiver_internal_return_type<'a>(
    receiver: &'a SyntaxParamOutput,
    return_type: &'a SyntaxTypeOutput,
) -> &'a str {
    if receiver.is_mutable && is_unit_type_text(&return_type.text) {
        &receiver.annotation.text
    } else {
        &return_type.text
    }
}

/// Checks whether a type annotation names Terlan `Unit`.
///
/// Inputs:
/// - `text`: source type annotation text.
///
/// Output:
/// - `true` when `text` is the compact source spelling `Unit`.
///
/// Transformation:
/// - Normalizes whitespace using the same type-text comparison helper used by
///   trait/receiver validation; this intentionally does not treat arbitrary
///   aliases as `Unit`.
pub(super) fn is_unit_type_text(text: &str) -> bool {
    trait_type_text_equal(text, "Unit")
}

/// Checks syntax-output callable clauses against a declared function scheme.
///
/// Inputs:
/// - `callable_label`: diagnostic label such as `function add` or
///   `impl method to_string`.
/// - `callable_name`: bare function/method name used for trait-bound and
///   exhaustiveness diagnostics.
/// - `params`: declared callable parameters.
/// - `clauses`: parsed callable clauses with patterns, guards, and bodies.
/// - `scheme`: parsed parameter and return types for the callable.
/// - `fallback_span`: span used for diagnostics that are not tied to one
///   clause.
/// - `alias_names`: local/imported names that may appear in patterns.
/// - `aliases`: visible type aliases used for expected/inferred comparison.
/// - `expr_ctx`: expression inference context.
/// - `diagnostics`: output diagnostic buffer.
/// - `requires_pure_body`: whether the callable carries `@pure`.
/// - `effectful_local_calls`: same-module functions with direct structural
///   effects.
/// - `imported_effects`: selected and qualified imported functions lacking an
///   explicit purity proof.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Instantiates the callable scheme per clause, checks pattern bindings
///   against parameter types, infers the clause body, and unifies it with the
///   declared return type. The same path is used for normal functions and
///   explicit trait impl methods so adapter bodies cannot bypass typechecking.
struct CallableDeclaration<'a> {
    label: &'a str,
    name: &'a str,
    params: &'a [SyntaxParamOutput],
    clauses: &'a [SyntaxFunctionClauseOutput],
    scheme: &'a FunctionScheme,
    binders: &'a HashMap<String, TypeVarId>,
    fallback_span: Span,
    requires_pure_body: bool,
    requires_trait_purity: bool,
}

struct CallableCheckEnvironment<'a> {
    alias_names: &'a HashSet<String>,
    aliases: &'a HashMap<String, TypeAlias>,
    expr_ctx: &'a ExprInferContext<'a>,
    effectful_local_calls: &'a HashSet<(String, usize)>,
    conditional_local_calls: &'a HashSet<(String, usize)>,
    imported_effects: &'a ImportedEffectFacts,
}

#[path = "declarations/callable_checks.rs"]
mod callable_checks;
use callable_checks::check_syntax_callable_clauses;
