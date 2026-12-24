//! Preserve provider-local alias names in the evidence used for dispatch.

use super::*;

/// A short name alone can only identify a unique declaration. When two
/// providers use it, qualify references in their copied signatures and
/// alias bodies. The checked expressions and patterns keep their original
/// identities, including constructors selected by the scrutinee type.
pub(super) fn collect(
    cores: &[CoreModule],
    groups: &mut HashMap<OverloadKey, Vec<OverloadCandidate>>,
    returns: &mut CallableSignatures,
) -> AliasBodies {
    let mut seen = HashSet::new();
    let mut shared = HashSet::new();
    for declaration in cores.iter().flat_map(|core| &core.types) {
        if declaration.core_body.is_some() && !seen.insert(declaration.name.as_str()) {
            shared.insert(declaration.name.as_str());
        }
    }

    let mut aliases = AliasBodies::new();
    let mut scopes = HashMap::new();
    for core in cores {
        let local = core
            .types
            .iter()
            .filter(|decl| decl.core_body.is_some() && shared.contains(decl.name.as_str()))
            .map(|decl| (decl.name.as_str(), format!("{}.{}", core.module, decl.name)))
            .collect::<HashMap<_, _>>();
        for declaration in &core.types {
            let Some(body) = &declaration.core_body else {
                continue;
            };
            let mut alias = AliasBody {
                opaque: declaration.visibility.is_opaque(),
                params: declaration.parameter_names(),
                body: body.clone(),
            };
            qualify(&mut alias.body, &alias.params, &local);
            if !shared.contains(declaration.name.as_str()) {
                aliases.insert(declaration.name.clone(), alias.clone());
            }
            aliases.insert(format!("{}.{}", core.module, declaration.name), alias);
        }
        if !local.is_empty() {
            scopes.insert(core.module.as_str(), local);
        }
    }
    let qualify_signature =
        |owner: &str, params: &[String], inputs: &mut [CoreType], result: &mut CoreType| {
            if let Some(local) = scopes.get(owner) {
                for ty in inputs.iter_mut().chain(std::iter::once(result)) {
                    qualify(ty, params, local);
                }
            }
        };
    for ((owner, _, _), call) in returns {
        qualify_signature(
            owner,
            &call.generic_params,
            &mut call.parameters,
            &mut call.result,
        );
    }
    for call in groups.values_mut().flatten() {
        qualify_signature(
            &call.module,
            &call.generic_params,
            &mut call.parameters,
            &mut call.result,
        );
    }
    aliases
}

fn qualify(ty: &mut CoreType, params: &[String], local: &HashMap<&str, String>) {
    if !local.is_empty() {
        ty.visit_names_mut(&mut |name| {
            if let Some(owner) = local.get(name.as_str()) {
                if !params.contains(name) {
                    name.clone_from(owner);
                }
            }
        });
    }
}
