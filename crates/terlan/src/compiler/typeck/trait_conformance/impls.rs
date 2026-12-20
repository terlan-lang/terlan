use super::*;

pub(super) struct TraitImplSignatureContext<'a> {
    pub(super) resolved: &'a ResolvedModule,
    pub(super) names: &'a HashSet<String>,
    pub(super) trait_map: &'a HashMap<String, ParsedTraitSignature>,
    pub(super) alias_names: &'a HashSet<String>,
    pub(super) aliases: &'a HashMap<String, TypeAlias>,
    pub(super) type_refs: &'a HashMap<String, String>,
    pub(super) local_types: &'a HashMap<String, QualifiedTypeName>,
    pub(super) require_implementation: bool,
}

/// Validates one parsed explicit trait implementation against its trait.
///
/// Inputs:
/// - `impl_decl`: parsed impl target, owner type, and method signatures.
/// - `impl_span`: source span used for impl-level diagnostics.
/// - `trait_map`: known local/imported trait signatures.
/// - `inheritance_cache`: memoized inherited method sets by trait name.
/// - `diagnostics`: output diagnostic buffer.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Resolves inheritance, specializes type parameters, and checks coverage.
pub(super) fn check_parsed_trait_impl_signature(
    impl_decl: &ParsedTraitImpl,
    impl_span: Span,
    context: TraitImplSignatureContext<'_>,
    inheritance_cache: &mut HashMap<String, Option<HashMap<String, TraitMethodSignature>>>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let TraitImplSignatureContext {
        resolved,
        names,
        trait_map,
        alias_names,
        aliases,
        type_refs,
        local_types,
        require_implementation,
    } = context;
    let Some(trait_signature) = trait_map.get(&impl_decl.target.name) else {
        diagnostics.push(Diagnostic {
            span: impl_span,
            message: format!("unknown trait `{}` in impl", impl_decl.target.name,),
            severity: DiagSeverity::Error,
        });
        return;
    };

    let inherited_methods = collect_trait_methods_with_inheritance(
        trait_map,
        &impl_decl.target.name,
        inheritance_cache,
        &mut HashSet::new(),
    )
    .unwrap_or_default();

    if impl_decl.target.type_args.len() != trait_signature.type_params.len() {
        diagnostics.push(Diagnostic {
            span: impl_span,
            message: format!(
                "trait `{}` expects {} type parameter(s), found {}",
                impl_decl.target.name,
                trait_signature.type_params.len(),
                impl_decl.target.type_args.len()
            ),
            severity: DiagSeverity::Error,
        });
        return;
    };

    if let Some(for_type) = &impl_decl.for_type {
        if for_type.trim().is_empty() {
            diagnostics.push(Diagnostic {
                span: impl_span,
                message: format!(
                    "impl of trait `{}` must declare a non-empty owner type",
                    impl_decl.target.name
                ),
                severity: DiagSeverity::Error,
            });
            return;
        }
    }

    let mut seen_methods = HashSet::new();

    for method in &impl_decl.methods {
        if !seen_methods.insert(method.name.clone()) {
            diagnostics.push(Diagnostic {
                span: method.span,
                message: format!(
                    "duplicate method `{}` in impl {}",
                    method.name, impl_decl.target.name
                ),
                severity: DiagSeverity::Error,
            });
            continue;
        }

        let Some(expected) = inherited_methods.get(&method.name) else {
            diagnostics.push(Diagnostic {
                span: method.span,
                message: format!(
                    "method `{}` is not declared in trait `{}`",
                    method.name, impl_decl.target.name
                ),
                severity: DiagSeverity::Error,
            });
            continue;
        };

        if expected.has_receiver != method.has_receiver {
            diagnostics.push(Diagnostic {
                span: method.span,
                message: format!(
                    "method `{}` in trait `{}` {} an explicit receiver",
                    method.name,
                    impl_decl.target.name,
                    if expected.has_receiver {
                        "requires"
                    } else {
                        "does not declare"
                    }
                ),
                severity: DiagSeverity::Error,
            });
            continue;
        }

        let implicit = interface_contract::implicit_method_parameters(
            &expected.generic_params,
            &method.generic_params,
            &impl_decl.generic_params,
            method
                .params
                .iter()
                .chain(std::iter::once(&method.return_type))
                .map(String::as_str),
            names,
        );
        // Native functions take explicitly written binders first. For the
        // contract comparison put the implicit slots back in declaration order.
        let mut written = method.generic_params.iter();
        let method_params = expected
            .generic_params
            .iter()
            .filter_map(|slot| {
                if implicit.contains(slot) {
                    Some(slot)
                } else {
                    written.next()
                }
            })
            .cloned()
            .collect::<Vec<_>>();
        let method_params = if implicit.is_empty()
            || implicit.len() + method.generic_params.len() != expected.generic_params.len()
        {
            &method.generic_params
        } else {
            &method_params
        };
        let scope = MethodScope {
            resolved,
            owner_params: &impl_decl.generic_params,
            method_params,
            bounds: &method.generic_bounds,
            refs: type_refs,
        };
        let contract = match scope.resolve(trait_signature, &impl_decl.target, expected) {
            Ok(contract) => contract,
            Err(reason) => {
                diagnostics.push(Diagnostic {
                    span: method.span,
                    message: format!(
                        "method `{}` in trait `{}` {reason}",
                        method.name, impl_decl.target.name
                    ),
                    severity: DiagSeverity::Error,
                });
                continue;
            }
        };
        let specialized_params = contract.params;
        let specialized_return = contract.result;

        if specialized_params.len() != method.params.len() {
            diagnostics.push(Diagnostic {
                span: method.span,
                message: format!(
                    "method `{}` in trait `{}` has arity {}, found {}",
                    method.name,
                    impl_decl.target.name,
                    specialized_params.len(),
                    method.params.len()
                ),
                severity: DiagSeverity::Error,
            });
            continue;
        }

        for (idx, (expected_type, found_type)) in
            specialized_params.iter().zip(&method.params).enumerate()
        {
            if let Some(requirement) = mutability_mismatch(
                expected.params[idx].is_mutable,
                method.mutable_params.get(idx).copied().unwrap_or(false),
            ) {
                diagnostics.push(Diagnostic {
                    span: method.span,
                    message: format!(
                        "method `{}` parameter {} in trait `{}` {requirement}",
                        method.name,
                        idx + 1,
                        impl_decl.target.name
                    ),
                    severity: DiagSeverity::Error,
                });
            }
            if !found_type.trim().is_empty()
                && !trait_impl_type_equal(
                    expected_type,
                    found_type,
                    alias_names,
                    aliases,
                    local_types,
                )
            {
                diagnostics.push(Diagnostic {
                    span: method.span,
                    message: format!(
                        "method `{}` parameter {} in trait `{}` expects {}, found {}{}",
                        method.name,
                        idx + 1,
                        impl_decl.target.name,
                        expected_type,
                        found_type,
                        original_contract(&expected.params[idx].ty, expected_type)
                    ),
                    severity: DiagSeverity::Error,
                });
            }
        }

        if !method.return_type.trim().is_empty()
            && !trait_impl_type_equal(
                &specialized_return,
                &method.return_type,
                alias_names,
                aliases,
                local_types,
            )
        {
            diagnostics.push(Diagnostic {
                span: method.span,
                message: format!(
                    "method `{}` return type in trait `{}` expects {}, found {}{}",
                    method.name,
                    impl_decl.target.name,
                    specialized_return,
                    method.return_type,
                    original_contract(&expected.return_type, &specialized_return)
                ),
                severity: DiagSeverity::Error,
            });
        }
    }

    if !require_implementation {
        return;
    }
    for (expected_method, expected_signature) in &inherited_methods {
        if !impl_decl
            .methods
            .iter()
            .any(|method| &method.name == expected_method)
            && !expected_signature.has_default
        {
            diagnostics.push(Diagnostic {
                span: impl_span,
                message: format!(
                    "missing method `{}` in impl of trait `{}`",
                    expected_method, impl_decl.target.name
                ),
                severity: DiagSeverity::Error,
            });
        }
    }
}

/// Compares specialized trait and impl method types through transparent aliases.
fn trait_impl_type_equal(
    expected: &str,
    found: &str,
    alias_names: &HashSet<String>,
    aliases: &HashMap<String, TypeAlias>,
    local_types: &HashMap<String, QualifiedTypeName>,
) -> bool {
    if trait_type_text_equal(expected, found) {
        return true;
    }

    let mut vars = HashMap::new();
    let mut next_var = 0;
    let Some(expected) = parse_type_expr(expected, alias_names, &mut vars, &mut next_var) else {
        return false;
    };
    let Some(found) = parse_type_expr(found, alias_names, &mut vars, &mut next_var) else {
        return false;
    };

    // Local alias bodies can reintroduce unqualified struct arguments after
    // the two method signatures have already been qualified.
    let canonical = |ty| qualify_type_names(&expand_type_aliases(ty, aliases), local_types);
    canonical(&expected) == canonical(&found)
}
