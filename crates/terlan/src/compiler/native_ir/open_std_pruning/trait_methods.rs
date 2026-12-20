//! Trait-instance graph nodes retain implementations until typed selection.

use super::*;

fn identities(cores: &[&CoreModule]) -> Vec<(FunctionKey, FunctionKey)> {
    let mut identities = cores
        .iter()
        .flat_map(|core| {
            core.functions.iter().flat_map(move |function| {
                function.trait_method.iter().flat_map(move |identity| {
                    let mut owners = vec![identity.trait_name.clone()];
                    if let Some(short) = identity.trait_name.rsplit('.').next() {
                        if matches!(
                            (short, identity.method.as_str()),
                            ("IndexGet", "get_at") | ("IndexSet", "set_at")
                        ) {
                            owners.push(short.to_string());
                        }
                    }
                    // Receiver syntax retains implementation bodies until the
                    // checked receiver type selects one, even without a trait call.
                    if !function.params.is_empty() {
                        owners.push("__receiver__".to_string());
                    }
                    if !identity.type_args.is_empty() {
                        owners.push(identity.dispatch_owner());
                    }
                    owners.push(crate::terlan_typeck::bound_trait_dispatch_owner(
                        &identity.trait_name,
                    ));
                    owners.into_iter().map(move |owner| {
                        (
                            (owner, identity.method.clone(), function.arity),
                            (core.module.clone(), function.name.clone(), function.arity),
                        )
                    })
                })
            })
        })
        .collect::<Vec<_>>();
    identities.extend(declaration_site_identities(cores));
    identities
}

/// Recovers dispatch nodes for declaration-site `implements` methods.
///
/// Interface round-tripping intentionally records these as conformance facts,
/// not explicit method adapters. Reachability must therefore use the same
/// facts as overload selection or a qualified trait call can prune its only
/// executable receiver before selection runs.
fn declaration_site_identities(cores: &[&CoreModule]) -> Vec<(FunctionKey, FunctionKey)> {
    let mut identities = Vec::new();
    for core in cores {
        let scope = super::super::conformance::Scope::new(core);
        for conformance in &core.trait_conformances {
            let Some((identity, owner_type)) = scope.method_owner(conformance) else {
                continue;
            };
            let dispatch_owner = identity.dispatch_owner();
            let trait_name = identity.trait_name;
            let bound_dispatch_owner =
                crate::terlan_typeck::bound_trait_dispatch_owner(&trait_name);
            for function in &core.functions {
                let receiver_type = function
                    .params
                    .first()
                    .and_then(|parameter| parameter.core_ty.as_ref())
                    .cloned()
                    .map(|mut ty| {
                        scope.qualify(&mut ty, &function.generic_params);
                        ty
                    });
                if !function.receiver_method
                    || function.trait_method.is_some()
                    || receiver_type.as_ref() != Some(&owner_type)
                {
                    continue;
                }
                let implementation = (core.module.clone(), function.name.clone(), function.arity);
                for owner in [&trait_name, &dispatch_owner, &bound_dispatch_owner] {
                    identities.push((
                        (
                            owner.clone(),
                            super::super::conformance::declaration_site_method_name(&function.name),
                            function.arity,
                        ),
                        implementation.clone(),
                    ));
                }
            }
        }
    }
    identities
}

/// Includes dispatch nodes in exact qualified call resolution.
pub(super) fn providers<'a>(cores: &'a [&'a CoreModule]) -> impl Iterator<Item = FunctionKey> + 'a {
    identities(cores).into_iter().map(|(dispatch, _)| dispatch)
}

/// Retains all candidates for a reachable dispatch; selection still rejects
/// ambiguous, inaccessible or incompatible implementations before native code.
pub(super) fn add_edges(
    cores: &[&CoreModule],
    edges: &mut HashMap<FunctionKey, HashSet<FunctionKey>>,
) {
    for (dispatch, implementation) in identities(cores) {
        edges.entry(dispatch).or_default().insert(implementation);
    }
}
