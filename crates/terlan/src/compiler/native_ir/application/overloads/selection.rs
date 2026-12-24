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
                    type_scoring::infer_argument(
                        expected,
                        actual,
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
        })
        .collect::<Vec<_>>();
    matches.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));
    let Some((best_score, best)) = matches.first().copied() else {
        return Err(format!(
            "error[native_ir.overload_no_match]: `{source_name}/{}` has no overload matching `{}`",
            arguments.len(),
            argument_contract(arguments)
        ));
    };
    // A missing operand cannot select between different input contracts.
    // Even an exact match elsewhere could otherwise choose a body the
    // checker excluded, including one with an identical physical layout.
    let missing_discriminator = arguments.iter().enumerate().any(|(i, actual)| {
        actual.is_none()
            && matches
                .iter()
                .skip(1)
                .any(|(_, candidate)| candidate.parameters.get(i) != best.parameters.get(i))
    });
    if missing_discriminator || matches.get(1).is_some_and(|next| next.0 == best_score) {
        return Err(format!(
            "error[native_ir.overload_ambiguous]: `{source_name}/{}` remains ambiguous for `{}`",
            arguments.len(),
            argument_contract(arguments)
        ));
    }
    Ok(best)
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
