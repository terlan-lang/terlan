//! Group source signatures before materializing native overload candidates.

use super::*;
use crate::terlan_typeck::CoreFunction;

/// The common singleton only needs a borrowed key and a reference. Keep
/// source order until duplicate signatures and stable names are resolved.
pub(super) fn collect_overload_groups(
    cores: &[CoreModule],
) -> HashMap<OverloadKey, Vec<OverloadCandidate>> {
    let mut declarations = HashMap::<_, (&CoreFunction, Vec<&CoreFunction>)>::new();
    for core in cores {
        for function in &core.functions {
            declarations
                .entry((core.module.as_str(), function.name.as_str(), function.arity))
                .and_modify(|(_, rest)| rest.push(function))
                .or_insert_with(|| (function, Vec::new()));
        }
    }
    let mut groups = HashMap::new();
    for ((module, name, arity), (first, rest)) in declarations {
        if rest.is_empty() {
            continue;
        }
        let mut candidates = std::iter::once(first)
            .chain(rest)
            .filter_map(|function| OverloadCandidate::from_function(module, function))
            .collect::<Vec<_>>();
        if candidates.len() < 2 {
            continue;
        }
        candidates.sort_by_cached_key(|candidate| {
            candidate
                .parameters
                .iter()
                .map(|parameter| core_type_contract_text(Some(parameter)))
                .collect::<Vec<_>>()
                .join(",")
        });
        // Preserve duplicate declarations for the ordinary admission diagnostic.
        if candidates
            .windows(2)
            .any(|pair| pair[0].parameters == pair[1].parameters)
        {
            continue;
        }
        for (index, candidate) in candidates.iter_mut().enumerate() {
            candidate.internal_name = format!("{name}__terlan_overload_{index}");
        }
        groups.insert((module.to_owned(), name.to_owned(), arity), candidates);
    }
    groups
}

/// Renames declarations by matching their complete parameter contracts.
pub(super) fn rename_overload_declarations(
    cores: &mut [CoreModule],
    groups: &HashMap<OverloadKey, Vec<OverloadCandidate>>,
) -> Result<(), String> {
    if groups.is_empty() {
        return Ok(());
    }
    let by_name = groups
        .iter()
        .map(|((module, name, arity), candidates)| {
            ((module.as_str(), name.as_str(), *arity), candidates)
        })
        .collect::<HashMap<_, _>>();
    for core in cores {
        let mut renames = Vec::new();
        let occupied = std::cell::LazyCell::new(|| {
            core.functions
                .iter()
                .map(|function| (function.name.as_str(), function.arity))
                .collect::<HashSet<_>>()
        });
        for (index, function) in core.functions.iter().enumerate() {
            let Some(candidates) =
                by_name.get(&(core.module.as_str(), function.name.as_str(), function.arity))
            else {
                continue;
            };
            if function
                .params
                .iter()
                .any(|parameter| parameter.core_ty.is_none())
            {
                return Err(format!(
                    "error[native_ir.overload_type]: `{}` has an untyped overload parameter",
                    function.name
                ));
            }
            let candidate = candidates.iter()
                .find(|candidate| candidate.parameters.iter().eq(function.params.iter().filter_map(|param| param.core_ty.as_ref())))
                .ok_or_else(|| format!(
                    "error[native_ir.overload_identity]: `{}` has no retained typed overload identity",
                    function.name
                ))?;
            if occupied.contains(&(candidate.internal_name.as_str(), candidate.arity)) {
                return Err(format!(
                    "error[native_ir.overload_name_collision]: generated identity `{}` collides with a source function",
                    candidate.internal_name
                ));
            }
            renames.push((index, &candidate.internal_name));
        }
        for (index, name) in renames {
            core.functions[index].name.clone_from(name);
        }
    }
    Ok(())
}
