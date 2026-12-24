use super::super::super::{call_composition, stable_export_id, NativeFunction};
use super::*;

pub(super) type ProfileInputSnapshot = (
    Vec<(usize, bool, u64)>,
    (
        Option<u64>,
        Vec<(call_composition::DynamicCallSignature, u64)>,
    ),
);

pub(super) type CachedProfileLowering = (
    NativeFunction,
    Vec<NativeContinuation>,
    Vec<NativeFunction>,
    HashSet<u64>,
);

pub(super) fn profile_input_snapshot(
    relevant_profiles: &[usize],
    dynamic_signatures: Option<&[call_composition::DynamicCallSignature]>,
    call_profiles: &HashMap<usize, ComposedCallProfile>,
    call_profile_generations: &HashMap<usize, u64>,
    dynamic_profile_generation: u64,
    dynamic_signature_generations: &HashMap<call_composition::DynamicCallSignature, u64>,
) -> ProfileInputSnapshot {
    let dynamic_snapshot = match dynamic_signatures {
        Some(signatures) => (
            None,
            signatures
                .iter()
                .map(|signature| {
                    (
                        signature.clone(),
                        dynamic_signature_generations
                            .get(signature)
                            .copied()
                            .unwrap_or(0),
                    )
                })
                .collect(),
        ),
        None => (Some(dynamic_profile_generation), Vec::new()),
    };
    (
        relevant_profiles
            .iter()
            .copied()
            .map(|dependency| {
                (
                    dependency,
                    call_profiles.contains_key(&dependency),
                    call_profile_generations
                        .get(&dependency)
                        .copied()
                        .unwrap_or(0),
                )
            })
            .collect(),
        dynamic_snapshot,
    )
}

pub(super) fn recursive_profile_inputs(
    recursive_seed: bool,
    component: &[usize],
    call_profiles: &HashMap<usize, ComposedCallProfile>,
    seed_profiles: &HashMap<usize, ComposedCallProfile>,
) -> Option<HashMap<usize, ComposedCallProfile>> {
    if !recursive_seed {
        return None;
    }
    // On the first visit every member normally still has its seed. Borrow
    // the live table until a refined or removed member needs an override.
    // Only component members may be reset, never external dependencies.
    let mut inputs = None;
    for native in component {
        if let Some(seed) = seed_profiles.get(native) {
            if call_profiles.get(native) != Some(seed) {
                inputs
                    .get_or_insert_with(|| call_profiles.clone())
                    .insert(*native, seed.clone());
            }
        }
    }
    inputs
}

fn snapshot_changes_only_in_component(
    previous: &ProfileInputSnapshot,
    current: &ProfileInputSnapshot,
    component: &HashSet<usize>,
) -> bool {
    if previous.1 != current.1 || previous.0.len() != current.0.len() {
        return false;
    }
    // Both snapshots are built from the same sorted dependency list.
    // A component may refresh its generations, never exchange identities.
    previous
        .0
        .iter()
        .zip(&current.0)
        .all(|(old, new)| old == new || (old.0 == new.0 && component.contains(&new.0)))
}

pub(super) fn relevant_profiles<'a>(
    candidate: usize,
    component: &[usize],
    dependencies: &'a [Vec<usize>],
) -> std::borrow::Cow<'a, [usize]> {
    let direct = &dependencies[candidate];
    if component.is_empty() {
        return std::borrow::Cow::Borrowed(direct);
    }
    let mut relevant = direct.clone();
    relevant.extend_from_slice(component);
    relevant.sort_unstable();
    relevant.dedup();
    std::borrow::Cow::Owned(relevant)
}

pub(super) struct RecursiveComponentRefresh<'a, 'candidate> {
    pub(super) candidates: &'a [Candidate<'candidate>],
    pub(super) candidate_to_native: &'a HashMap<usize, usize>,
    pub(super) recursive_components: &'a [Option<Vec<usize>>],
    pub(super) referenced_dynamic_targets: &'a HashSet<u64>,
    pub(super) profile_dependencies: &'a [Vec<usize>],
    pub(super) profile_dynamic_signatures:
        &'a HashMap<usize, Vec<call_composition::DynamicCallSignature>>,
    pub(super) recursive_seed_call_profiles: &'a HashMap<usize, ComposedCallProfile>,
    pub(super) dynamic_profile_generation: u64,
    pub(super) dynamic_signature_generations:
        &'a HashMap<call_composition::DynamicCallSignature, u64>,
    pub(super) profile_lowerings: &'a mut HashMap<usize, CachedProfileLowering>,
    pub(super) profile_input_snapshots: &'a mut HashMap<usize, ProfileInputSnapshot>,
    pub(super) call_profiles: &'a mut HashMap<usize, ComposedCallProfile>,
    pub(super) profile_generation: &'a mut u64,
    pub(super) call_profile_generations: &'a mut HashMap<usize, u64>,
    pub(super) phase_refreshed: &'a mut HashSet<usize>,
    pub(super) refined_recursive_profiles: &'a mut HashSet<usize>,
}

impl RecursiveComponentRefresh<'_, '_> {
    pub(super) fn apply(
        &mut self,
        recursive_seed: bool,
        candidate_index: usize,
        component_natives: &[usize],
    ) -> Option<bool> {
        if !recursive_seed {
            return None;
        }
        let members = self.recursive_components[candidate_index]
            .as_deref()?
            .iter()
            .filter_map(|candidate| {
                self.candidate_to_native
                    .get(candidate)
                    .copied()
                    .map(|native| (*candidate, native))
            })
            .collect::<Vec<_>>();
        let component = component_natives.iter().copied().collect::<HashSet<_>>();
        let reusable = members.iter().all(|(candidate, native)| {
            let member = &self.candidates[*candidate];
            if self.referenced_dynamic_targets.contains(&stable_export_id(
                &member.core.module,
                &member.function.name,
                member.function.arity,
            )) || !self.profile_lowerings.contains_key(native)
            {
                return false;
            }
            let relevant =
                relevant_profiles(*candidate, component_natives, self.profile_dependencies);
            let current = profile_input_snapshot(
                &relevant,
                self.profile_dynamic_signatures
                    .get(native)
                    .map(Vec::as_slice),
                self.call_profiles,
                self.call_profile_generations,
                self.dynamic_profile_generation,
                self.dynamic_signature_generations,
            );
            self.profile_input_snapshots
                .get(native)
                .is_some_and(|previous| {
                    snapshot_changes_only_in_component(previous, &current, &component)
                })
        });
        if !reusable {
            return None;
        }

        // Every member converges to the same component-wide profile. Compute
        // its union and recursive contracts once, then install them atomically.
        let mut profile = self.call_profiles.get(component_natives.first()?)?.clone();
        for native in component_natives {
            if let Some(seed) = self.recursive_seed_call_profiles.get(native) {
                profile.merge_recursive_component_profile(seed);
            }
            if let Some(refined) = self.call_profiles.get(native) {
                profile.merge_recursive_component_profile(refined);
            }
        }
        let entries = profile.refresh_recursive_component_contract(component_natives);
        let mut changed = false;
        for (_, native) in &members {
            if let Some((function, continuations, _, _)) = self.profile_lowerings.get_mut(native) {
                call_composition::refresh_recursive_call_contracts(
                    &mut function.body,
                    &component,
                    &entries,
                );
                for continuation in continuations {
                    call_composition::refresh_recursive_call_contracts(
                        &mut continuation.body,
                        &component,
                        &entries,
                    );
                }
            }
            if self.call_profiles.get(native) != Some(&profile) {
                *self.profile_generation = (*self.profile_generation).saturating_add(1);
                self.call_profile_generations
                    .insert(*native, *self.profile_generation);
                self.call_profiles.insert(*native, profile.clone());
                changed = true;
            }
        }
        for (candidate, native) in members {
            let relevant =
                relevant_profiles(candidate, component_natives, self.profile_dependencies);
            self.profile_input_snapshots.insert(
                native,
                profile_input_snapshot(
                    &relevant,
                    self.profile_dynamic_signatures
                        .get(&native)
                        .map(Vec::as_slice),
                    self.call_profiles,
                    self.call_profile_generations,
                    self.dynamic_profile_generation,
                    self.dynamic_signature_generations,
                ),
            );
            self.phase_refreshed.insert(native);
            self.refined_recursive_profiles.insert(native);
        }
        Some(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recursive_inputs_copy_only_when_seed_overrides_are_needed() {
        let mut refined = ComposedCallProfile::pure();
        refined.entries = std::sync::Arc::new(vec![55]);
        let seeds = HashMap::from([
            (0, ComposedCallProfile::pure()),
            (1, ComposedCallProfile::pure()),
            (2, ComposedCallProfile::pure()),
        ]);
        let mut live = seeds.clone();
        live.insert(2, refined.clone());
        assert!(recursive_profile_inputs(true, &[0, 1], &live, &seeds).is_none());
        assert!(recursive_profile_inputs(true, &[], &live, &seeds).is_none());
        live.insert(0, refined.clone());
        live.remove(&1);
        assert!(recursive_profile_inputs(false, &[0, 1], &live, &seeds).is_none());
        let restored = recursive_profile_inputs(true, &[0, 1], &live, &seeds).unwrap();
        assert!(restored[&0] == seeds[&0]);
        assert!(restored[&1] == seeds[&1]);
        assert!(restored[&2] == refined);
        assert!(live[&0] == refined);
        assert!(!live.contains_key(&1));
    }

    #[test]
    fn component_refresh_keeps_external_dependencies_and_dynamic_signatures_exact() {
        let dependencies = [vec![1, 4]];
        let direct = relevant_profiles(0, &[], &dependencies);
        assert!(matches!(direct, std::borrow::Cow::Borrowed(_)));
        let relevant = relevant_profiles(0, &[1, 2], &dependencies);
        assert_eq!(&*relevant, &[1, 2, 4]);
        let snapshot = |changes: &[(usize, u64)], generation| {
            profile_input_snapshot(
                &relevant,
                None,
                &HashMap::new(),
                &changes.iter().copied().collect(),
                generation,
                &HashMap::new(),
            )
        };
        let previous = snapshot(&[], 0);
        let component = HashSet::from([1, 2]);
        let accepts = |current| snapshot_changes_only_in_component(&previous, &current, &component);
        assert!(accepts(snapshot(&[(1, 1), (2, 2)], 0)));
        assert!(!accepts(snapshot(&[(4, 1)], 0)));
        assert!(!accepts(snapshot(&[], 1)));
        let mut replaced = previous.clone();
        replaced.0[1].0 = 1;
        assert!(!accepts(replaced));
    }
}
