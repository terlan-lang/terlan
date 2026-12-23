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
                    crate::compiler::native_ir::generic_specialization::unify(
                        expected,
                        actual,
                        &candidate.generic_params,
                        &mut substitution,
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
    if matches.get(1).is_some_and(|next| next.0 == best_score) {
        return Err(format!(
            "error[native_ir.overload_ambiguous]: `{source_name}/{}` remains ambiguous for `{}`",
            arguments.len(),
            argument_contract(arguments)
        ));
    }
    Ok(best)
}
