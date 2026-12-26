//! Preserve the checked call form when a provider overloads a method name.
use super::*;

impl OverloadCandidate {
    /// Keep the declaration owner and visibility through every regrouping.
    /// A selected import can become a qualified call before final dispatch.
    pub(super) fn from_function(
        module: &str,
        function: &crate::terlan_typeck::CoreFunction,
    ) -> Option<Self> {
        Some(Self {
            module: module.to_owned(),
            public: function.public,
            receiver_method: function.receiver_method,
            selected_import: false,
            trait_method: false,
            generic_trait_method: false,
            arity: function.arity,
            internal_name: function.name.clone(),
            parameters: function
                .params
                .iter()
                .map(|param| param.core_ty.clone())
                .collect::<Option<_>>()?,
            result: function.core_return_type.clone()?,
            generic_params: crate::compiler::native_ir::generic_specialization::generic_parameters(
                function,
            ),
        })
    }

    pub(super) fn into_trait_method(mut self, public: bool) -> Self {
        self.public &= public;
        self.trait_method = true;
        self.generic_trait_method = !self.generic_params.is_empty();
        self
    }

    fn visible_to(&self, caller: &str) -> bool {
        self.public || self.module == caller
    }
}

/// Selects the unique most-specific candidate accepted by inferred arguments.
pub(super) fn select_candidate<'a>(
    candidates: &'a [OverloadCandidate],
    receiver_only: bool,
    arguments: &[Option<CoreType>],
    source_name: &str,
    current_module: &str,
    aliases: &AliasBodies,
) -> Result<&'a OverloadCandidate, String> {
    if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() {
        eprintln!(
            "[native-aot overload] module={current_module} call={source_name}/{} arguments={} candidates={:?}",
            arguments.len(),
            argument_contract(arguments),
            candidates
                .iter()
                .map(|candidate| (
                    candidate.module.as_str(),
                    candidate.internal_name.as_str(),
                    candidate
                        .parameters
                        .iter()
                        .map(CoreType::contract_text)
                        .collect::<Vec<_>>(),
                    candidate.selected_import,
                    candidate.public,
                    candidate.trait_method,
                    candidate.generic_trait_method,
                ))
                .collect::<Vec<_>>(),
        );
    }
    // A single explicit import has already been selected and typechecked by the
    // frontend. Likewise, a unique trait template's generic arguments are
    // checked by monomorphization. Neither needs overload scoring here.
    if let [candidate] = candidates {
        if (!receiver_only || candidate.receiver_method || candidate.trait_method)
            && (candidate.selected_import || candidate.trait_method)
            && candidate.visible_to(current_module)
        {
            return Ok(candidate);
        }
    }
    let mut matches = candidates
        .iter()
        .filter(|candidate| !receiver_only || candidate.receiver_method || candidate.trait_method)
        .filter_map(|candidate| {
            if !candidate.visible_to(current_module) {
                return None;
            }
            let mut score = 0usize;
            let mut substitution = HashMap::new();
            for (expected, actual) in candidate.parameters.iter().zip(arguments) {
                let Some(actual) = actual else {
                    continue;
                };
                if let Some(value) = type_match_score(expected, actual, aliases) {
                    score += value;
                } else if !candidate.generic_params.is_empty() {
                    if let CoreType::Named(name) = expected {
                        if let Some(bound) = substitution.get(name) {
                            if type_match_score(bound, actual, aliases).is_some() {
                                continue;
                            }
                        }
                    }
                    let expanded = expose_applied_alias(expected, actual, aliases, 0);
                    type_scoring::infer_argument(
                        expected,
                        expanded.as_ref().unwrap_or(actual),
                        &candidate.generic_params,
                        &mut substitution,
                        aliases,
                    )
                    .ok()?;
                } else {
                    return None;
                }
            }
            Some((score, candidate))
        });
    let Some((mut best_score, mut best)) = matches.next() else {
        return Err(format!(
            "error[native_ir.overload_no_match]: `{source_name}/{}` has no overload matching `{}`",
            arguments.len(),
            argument_contract(arguments)
        ));
    };
    // A missing operand cannot select between different input contracts.
    // Even an exact match elsewhere could otherwise choose a body the
    // checker excluded, including one with an identical physical layout.
    let incomplete = arguments.iter().any(Option::is_none);
    let mut tied = false;
    for (score, candidate) in matches {
        if incomplete
            && arguments.iter().enumerate().any(|(i, actual)| {
                actual.is_none() && candidate.parameters.get(i) != best.parameters.get(i)
            })
        {
            return Err(ambiguous(source_name, arguments));
        }
        if score > best_score {
            best_score = score;
            best = candidate;
            tied = false;
        } else if score == best_score {
            tied = true;
        }
    }
    if tied {
        return Err(ambiguous(source_name, arguments));
    }
    Ok(best)
}

fn ambiguous(source_name: &str, arguments: &[Option<CoreType>]) -> String {
    format!(
        "error[native_ir.overload_ambiguous]: `{source_name}/{}` remains ambiguous for `{}`",
        arguments.len(),
        argument_contract(arguments)
    )
}

/// Reveal only the constructor layers a generic overload needs to match.
/// Preserve nominal arguments at type-variable positions so later parameters
/// can still be checked against their original (possibly union) types.
pub(super) fn expose_applied_alias(
    expected: &CoreType,
    actual: &CoreType,
    aliases: &AliasBodies,
    depth: usize,
) -> Option<CoreType> {
    let CoreType::Apply { constructor, args } = expected else {
        return None;
    };
    if depth >= 16 {
        return None;
    }
    if let CoreType::Apply {
        constructor: name,
        args: values,
    } = actual
    {
        if name.rsplit('.').next() == constructor.rsplit('.').next() && args.len() == values.len() {
            let mut result = None;
            for (index, (arg, value)) in args.iter().zip(values).enumerate() {
                if let Some(inner) = expose_applied_alias(arg, value, aliases, depth + 1) {
                    result.get_or_insert_with(|| values.clone())[index] = inner;
                }
            }
            return result.map(|args| CoreType::Apply {
                constructor: name.clone(),
                args,
            });
        }
    }
    let body = type_scoring::expand_alias(actual, aliases)?;
    Some(expose_applied_alias(expected, &body, aliases, depth + 1).unwrap_or(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terlan_hir::resolve_syntax_module_output;
    use crate::terlan_syntax::parse_module_as_syntax_output;
    use crate::terlan_typeck::lower_syntax_module_output_to_core;

    #[test]
    fn missing_discriminator_cannot_be_outscored_by_other_arguments() {
        let syntax = parse_module_as_syntax_output(
            r#"module overloads.Choice.
opaque type Mark[T] = Int.
pick(value: Mark[String], a: Term, b: Term): Bool -> true.
pick(value: Mark[Bool], a: Int, b: Int): Bool -> false.
"#,
        )
        .unwrap();
        let resolved = resolve_syntax_module_output(&syntax).module;
        let core = lower_syntax_module_output_to_core(&syntax, &resolved);
        let groups = collect_overload_groups(std::slice::from_ref(&core));
        let candidates = &groups[&(core.module.clone(), "pick".into(), 3)];
        let arguments = [None, Some(CoreType::Int), Some(CoreType::Int)];
        let error = select_candidate(
            candidates,
            false,
            &arguments,
            "pick",
            &core.module,
            &HashMap::new(),
        )
        .unwrap_err();
        assert!(error.contains("native_ir.overload_ambiguous"), "{error}");
    }
}

#[cfg(test)]
mod ranking_tests {
    use super::*;
    use crate::compiler::native_ir::lowering_test_support::signature_payloads;
    use crate::compiler::native_ir::source_constructor_test::checked_source_cores;

    #[test]
    fn later_exact_overload_beats_an_earlier_tie_without_guessing_missing_inputs() {
        let cores =
            checked_source_cores(&["module ranking.Calls. pub pick(x: Int, y: Bool): Bool -> y."]);
        let base =
            OverloadCandidate::from_function("ranking.Calls", &cores[0].functions[0]).unwrap();
        let alias = AliasBodies::new();
        let wrapped = |payload| CoreType::Apply {
            constructor: "ranking.Box".into(),
            args: vec![payload],
        };
        for payload in signature_payloads() {
            let actual = wrapped(payload.clone());
            let candidate = |name: &str, ty| OverloadCandidate {
                internal_name: name.to_owned(),
                parameters: vec![ty, CoreType::Bool],
                ..base.clone()
            };
            let mut group = [
                candidate("any", CoreType::Term),
                candidate("open", CoreType::Dynamic),
                candidate("exact", actual.clone()),
            ];
            let select = |options: &[OverloadCandidate], inputs: &[Option<CoreType>]| {
                select_candidate(options, false, inputs, "pick", "ranking.Calls", &alias)
                    .map(|c| c.internal_name.clone())
            };
            let inputs = [Some(actual), None];
            for _ in 0..group.len() {
                assert_eq!(select(&group, &inputs).unwrap(), "exact");
                let err = select(&group, &[None, Some(CoreType::Bool)]).unwrap_err();
                assert!(err.contains("native_ir.overload_ambiguous"), "{err}");
                group.rotate_left(1);
            }
            let err = select(&group[..2], &inputs).unwrap_err();
            assert!(err.contains("native_ir.overload_ambiguous"), "{err}");
            group[0].parameters[1] = wrapped(CoreType::Named("ranking.Other".into()));
            let err = select(&group, &inputs).unwrap_err();
            assert!(err.contains("native_ir.overload_ambiguous"), "{err}");
        }
    }

    #[test]
    fn expanded_alias_never_counts_deferred_payloads_as_overload_evidence() {
        let name = CoreType::Named("ranking.Pending".into());
        for payload in signature_payloads() {
            let aliases = AliasBodies::from([(
                "ranking.Pending".into(),
                AliasBody {
                    opaque: false,
                    params: vec![],
                    body: CoreType::Apply {
                        constructor: "ranking.Pair".into(),
                        args: vec![payload, CoreType::Deferred],
                    },
                },
            )]);
            for domain in [CoreType::Term, CoreType::Dynamic] {
                assert_eq!(type_match_score(&domain, &name, &aliases), None);
            }
        }
    }
}
