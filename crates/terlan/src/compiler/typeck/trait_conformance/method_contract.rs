//! Resolve a method contract in the implementation's binder scope.

use super::*;

pub(super) struct MethodContract {
    pub(super) params: Vec<String>,
    pub(super) result: String,
}

pub(super) struct MethodScope<'a> {
    pub(super) resolved: &'a ResolvedModule,
    pub(super) owner_params: &'a [String],
    pub(super) method_params: &'a [String],
    pub(super) bounds: &'a [String],
    pub(super) refs: &'a HashMap<String, String>,
}

impl MethodScope<'_> {
    /// Substitute the trait and method binders simultaneously. For example,
    /// replacing Input with Item must not capture an independent method Item.
    pub(super) fn resolve(
        &self,
        signature: &ParsedTraitSignature,
        instance: &ParsedTraitInstance,
        method: &TraitMethodSignature,
    ) -> Result<MethodContract, String> {
        let expected = &method.generic_params;
        let found = self.method_params;
        if expected.len() != found.len() {
            return Err(format!(
                "expects {} method type parameter(s), found {}",
                expected.len(),
                found.len()
            ));
        }
        let mut params = signature.type_params.clone();
        let mut arguments = instance.type_args.clone();
        for (declared, actual) in expected.iter().zip(found) {
            let name = normalize_type_param_name(actual);
            if self
                .owner_params
                .iter()
                .any(|owner| normalize_type_param_name(owner) == name)
            {
                return Err(format!(
                    "uses `{name}` where a method binder shadows an implementation parameter"
                ));
            }
            params.push(declared.clone());
            arguments.push(name);
        }
        let binders = self
            .owner_params
            .iter()
            .chain(found)
            .cloned()
            .collect::<Vec<_>>();
        let qualify = |text: &str| {
            crate::terlan_hir::qualify_syntax_type_text_with_binders(text, self.refs, &binders)
        };
        let resolve = |text: &str| qualify(&specialize_trait_type_text(text, &params, &arguments));
        for (declared, actual) in expected.iter().zip(found) {
            if !trait_type_text_equal(&resolve(declared), &qualify(actual)) {
                return Err(format!(
                    "expects method type parameter `{declared}`, found `{actual}`"
                ));
            }
        }
        if !self.bounds.is_empty() {
            let allowed = requirements(
                method.generic_bounds.iter().map(|b| resolve(b)),
                self.resolved,
            )?;
            for bound in requirements(self.bounds.iter().map(|b| qualify(b)), self.resolved)? {
                if !allowed
                    .iter()
                    .any(|other| trait_type_text_equal(other, &bound))
                {
                    return Err(format!("requires an additional bound `{bound}`"));
                }
            }
        }
        Ok(MethodContract {
            params: method.params.iter().map(|p| resolve(&p.ty)).collect(),
            result: resolve(&method.return_type),
        })
    }
}

/// Conjoined requirements may be written in any order. An implementation
/// may use fewer requirements, but callers cannot supply additional evidence.
fn requirements(
    bounds: impl Iterator<Item = String>,
    resolved: &ResolvedModule,
) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for bound in bounds {
        let (subject, traits) = bound
            .split_once(':')
            .map_or((None, bound.as_str()), |(subject, traits)| {
                (Some(subject.trim()), traits)
            });
        for requirement in split_top_level_plus(traits) {
            let invalid = || format!("has an invalid bound `{bound}`");
            let mut instance = parse_trait_instance_from_text(&requirement).ok_or_else(invalid)?;
            // A selected name, an alias and a serialized witness can all
            // denote one provider. Never match different providers by leaf.
            instance.name =
                trait_provider_path(&instance.name, &resolved.name, &resolved.imported_traits);
            if let Some(subject) = subject {
                if instance.type_args.is_empty() {
                    instance.type_args.push(subject.to_owned());
                }
            }
            result.push(trait_instance_key(&instance).ok_or_else(invalid)?);
        }
    }
    Ok(result)
}

pub(super) fn original_contract(original: &str, resolved: &str) -> String {
    if trait_type_text_equal(original, resolved) {
        String::new()
    } else {
        format!(" (declared as `{original}`)")
    }
}

pub(super) fn mutability_mismatch(required: bool, actual: bool) -> Option<&'static str> {
    match (required, actual) {
        (true, false) => Some("must be mutable"),
        (false, true) => Some("must be immutable"),
        _ => None,
    }
}
