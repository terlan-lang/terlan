//! Identify receiver parameters from the complete trait contract.
use super::*;

/// A trait parameter is the owner only when all declared receivers identify
/// the same parameter. An associated function contributes no evidence.
#[derive(Clone, Copy)]
pub(super) struct Owner {
    pub(super) index: usize,
    pub(super) arity: usize,
}

impl Owner {
    pub(super) fn from_receivers<'a>(
        params: &[String],
        receivers: impl Iterator<Item = (&'a str, &'a [String])>,
    ) -> Option<Self> {
        let mut index = None;
        for (name, generics) in receivers {
            let (head, arguments) =
                trait_application(name.trim()).unwrap_or((name.trim(), Vec::new()));
            if generics
                .iter()
                .any(|param| param.split('[').next().is_some_and(|id| id.trim() == head))
            {
                return None;
            }
            // C[T] identifies C[_], while List[T] cannot identify a parameter T.
            let position = params.iter().position(|param| {
                if arguments.is_empty() {
                    return param == head;
                }
                trait_application(param)
                    .is_some_and(|(id, slots)| id == head && slots.len() == arguments.len())
            })?;
            if index.is_some_and(|other| other != position) {
                return None;
            }
            index = Some(position);
        }
        Some(Self {
            index: index?,
            arity: params.len(),
        })
    }

    pub(super) fn from_interface(signature: &TraitSignature) -> Option<Self> {
        Self::from_receivers(
            &signature.type_params,
            signature
                .methods
                .values()
                .filter(|method| method.has_receiver)
                .map(|method| {
                    (
                        method.params.first().map_or("", |p| p.annotation.as_str()),
                        method.generic_params.as_slice(),
                    )
                }),
        )
    }
}

pub(super) fn catalog<'a>(
    interfaces: impl Iterator<Item = &'a ModuleInterface> + Clone,
) -> HashMap<String, Owner> {
    let mut owners = HashMap::new();
    for interface in interfaces.clone() {
        for (name, signature) in &interface.traits {
            if let Some(owner) = Owner::from_interface(signature) {
                owners.insert(public_type_path(&interface.module, name), owner);
                owners.insert(format!("{}.{}", interface.module, name), owner);
            }
        }
    }
    // A child can consist entirely of inherited receivers. Project parent
    // positions through the written arguments, never through binder spelling.
    loop {
        let before = owners.len();
        for interface in interfaces.clone() {
            for (name, signature) in &interface.traits {
                if signature.super_traits.is_empty()
                    || signature.methods.values().any(|m| m.has_receiver)
                {
                    continue;
                }
                let key = public_type_path(&interface.module, name);
                if owners.contains_key(&key) {
                    continue;
                }
                let Some(receivers) = signature
                    .super_traits
                    .iter()
                    .map(|reference| {
                        let (head, args) = trait_application(reference)?;
                        let parent = owners
                            .get(head)
                            .or_else(|| owners.get(&format!("{}.{head}", interface.module)))?;
                        args.get(parent.index).copied()
                    })
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                if let Some(owner) = Owner::from_receivers(
                    &signature.type_params,
                    receivers.into_iter().map(|ty| (ty, &[][..])),
                ) {
                    owners.insert(key, owner);
                    owners.insert(format!("{}.{name}", interface.module), owner);
                }
            }
        }
        if before == owners.len() {
            break;
        }
    }
    owners
}

/// Use method contracts after inheritance substitution, before instantiation.
pub(crate) fn receiver_position<'a>(
    params: &[String],
    receivers: impl Iterator<Item = (&'a str, &'a [String])>,
) -> Option<usize> {
    Owner::from_receivers(params, receivers).map(|owner| owner.index)
}

/// Preserve imported and inherited receiver positions in executable conformance facts.
pub(crate) fn receiver_positions(resolved: &ResolvedModule) -> HashMap<String, usize> {
    catalog(
        resolved
            .interface_map
            .values()
            .chain(std::iter::once(&resolved.interface)),
    )
    .into_iter()
    .map(|(name, owner)| (name, owner.index))
    .collect()
}

/// Form the applied owner from its declaration, without variance or bounds.
pub(in crate::compiler::hir) fn declared_generic_type_text(
    name: &str,
    params: &[String],
) -> String {
    if params.is_empty() {
        return name.to_string();
    }
    let params = params
        .iter()
        .map(|param| {
            param
                .trim()
                .trim_start_matches(['-', '+'])
                .split_once("=>")
                .map(|(subject, _)| subject.trim())
                .unwrap_or_else(|| param.trim().trim_start_matches(['-', '+']))
                .split('[')
                .next()
                .unwrap_or_default()
                .trim()
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("{name}[{params}]")
}
