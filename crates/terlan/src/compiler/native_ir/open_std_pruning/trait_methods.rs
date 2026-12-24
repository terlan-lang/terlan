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

/// A default body is checked against its defining trait. Specialization
/// dispatches its bound calls through the concrete implementation that
/// forwarded to that body. Record these edges before dropping any methods,
/// even when the provider arrives in a later low-memory linking pass.
#[derive(Default)]
pub(super) struct DefaultCalls(Vec<Forwarder>);

struct Forwarder {
    caller: FunctionKey,
    provider: FunctionKey,
    contract: String,
    implementation: String,
}

impl DefaultCalls {
    pub(super) fn record(
        &mut self,
        function: &crate::terlan_typeck::CoreFunction,
        caller: &FunctionKey,
        calls: &HashSet<FunctionKey>,
    ) {
        let Some(identity) = &function.trait_method else {
            return;
        };
        for provider in calls {
            let Some(name) =
                crate::terlan_typeck::default_provider_trait(&provider.1, &identity.method)
            else {
                continue;
            };
            let owner = crate::terlan_hir::public_type_path(&provider.0, name);
            self.0.push(Forwarder {
                caller: caller.clone(),
                provider: provider.clone(),
                contract: crate::terlan_typeck::bound_trait_dispatch_owner(&owner),
                implementation: identity.dispatch_owner(),
            });
        }
    }

    pub(super) fn connect(&self, edges: &mut HashMap<FunctionKey, HashSet<FunctionKey>>) {
        for entry in &self.0 {
            let Some(calls) = edges.get(&entry.provider) else {
                continue;
            };
            let methods = calls
                .iter()
                .filter(|(owner, _, _)| *owner == entry.contract)
                .map(|(_, method, arity)| (entry.implementation.clone(), method.clone(), *arity))
                .collect::<Vec<_>>();
            edges
                .entry(entry.caller.clone())
                .or_default()
                .extend(methods);
        }
    }
}
