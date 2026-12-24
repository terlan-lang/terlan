//! Resolve the complete tail-call contract without repeatedly expanding
//! an already closed subtree.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use super::{ComposedCallProfile, ComposedContinuationProfile};

type CaptureList = Arc<Vec<(u64, usize)>>;
type Captures = HashMap<usize, CaptureList>;

/// Positions are valid only for these exact entry and continuation arrays.
/// Weak references prevent address reuse without keeping old bodies alive.
struct CheckedTarget {
    children: Weak<TailEntries>,
    entries: Weak<Vec<u64>>,
    continuations: Weak<Vec<ComposedContinuationProfile>>,
    positions: Vec<usize>,
    captures: CaptureList,
}

impl CheckedTarget {
    fn check(target: usize, profile: &ComposedCallProfile) -> super::super::NativeIrResult<Self> {
        let by_id = profile
            .continuations
            .iter()
            .enumerate()
            .map(|(index, node)| (node.id, index))
            .collect::<HashMap<_, _>>();
        let positions: Vec<_> = profile
            .entries
            .iter()
            .map(|entry| {
                by_id.get(entry).copied().ok_or_else(|| {
                    format!("tail target {target} advertises absent continuation {entry}")
                })
            })
            .collect::<Result<_, _>>()?;
        let captures = positions
            .iter()
            .map(|&index| {
                let node = &profile.continuations[index];
                (node.id, node.params.len())
            })
            .collect();
        Ok(Self {
            captures: Arc::new(captures),
            children: Arc::downgrade(&profile.tail_entries),
            entries: Arc::downgrade(&profile.entries),
            continuations: Arc::downgrade(&profile.continuations),
            positions,
        })
    }

    fn matches(&self, profile: &ComposedCallProfile) -> bool {
        self.children.as_ptr() == Arc::as_ptr(&profile.tail_entries)
            && self.entries.as_ptr() == Arc::as_ptr(&profile.entries)
            && self.continuations.as_ptr() == Arc::as_ptr(&profile.continuations)
    }
}

/// Every resolved target is recorded, including transitive targets. The weak
/// references identify the precise child tables used during that traversal.
/// They do not own previous generations or participate in ABI equality.
#[derive(Clone, Default)]
pub(in crate::compiler::native_ir) struct TailEntries {
    entries: Captures,
    covered: Vec<(usize, Arc<CheckedTarget>)>,
}

impl PartialEq for TailEntries {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl Eq for TailEntries {}

impl TailEntries {
    pub(in crate::compiler::native_ir) fn entries(&self) -> &Captures {
        &self.entries
    }

    /// Changing captures does not change reachability. Adding a new edge
    /// requires a fresh traversal before the table can prove closure again.
    pub(super) fn captures_mut(&mut self, target: usize) -> &mut Vec<(u64, usize)> {
        let captures = self.entries.entry(target).or_insert_with(|| {
            self.covered.clear();
            Arc::default()
        });
        Arc::make_mut(captures)
    }

    #[cfg(test)]
    pub(in crate::compiler::native_ir) fn entries_mut(&mut self) -> &mut Captures {
        self.covered.clear();
        &mut self.entries
    }

    pub(super) fn resolve<'a>(
        targets: Vec<usize>,
        profiles: &'a HashMap<usize, ComposedCallProfile>,
        mut admit: impl FnMut(&'a ComposedContinuationProfile),
    ) -> super::super::NativeIrResult<Self> {
        let mut resolved = Self::default();
        let mut pending = targets
            .into_iter()
            .map(|target| (target, None))
            .collect::<Vec<_>>();
        while let Some((target, previous)) = pending.pop() {
            if resolved.entries.contains_key(&target) {
                continue;
            }
            let profile = profiles.get(&target).ok_or_else(|| {
                format!("tail target {target} has no available suspension profile")
            })?;
            let children = &profile.tail_entries;
            let unchanged = previous.is_some_and(|prior: &Arc<CheckedTarget>| {
                prior.children.as_ptr() == Arc::as_ptr(children)
            });
            let checked = match previous {
                Some(prior) if prior.matches(profile) => Arc::clone(prior),
                _ => Arc::new(CheckedTarget::check(target, profile)?),
            };
            for &index in &checked.positions {
                admit(&profile.continuations[index]);
            }
            // Recursive merging may have changed the parent's local view.
            // Share only the capture list validated against this target.
            resolved
                .entries
                .insert(target, Arc::clone(&checked.captures));
            resolved.covered.push((target, checked));
            // The parent already queued this table's transitive targets.
            if unchanged {
                continue;
            }
            if children.covered.is_empty() {
                pending.extend(children.entries.keys().map(|&id| (id, None)));
            } else {
                pending.extend(
                    children
                        .covered
                        .iter()
                        .rev()
                        .map(|(id, table)| (*id, Some(table))),
                );
            }
        }
        Ok(resolved)
    }
}

#[cfg(test)]
impl From<HashMap<usize, Vec<(u64, usize)>>> for TailEntries {
    fn from(entries: HashMap<usize, Vec<(u64, usize)>>) -> Self {
        Self {
            entries: entries
                .into_iter()
                .map(|(id, captures)| (id, Arc::new(captures)))
                .collect(),
            covered: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::native_ir::{NativeExpr, NativeType};

    fn leaf(id: u64) -> ComposedCallProfile {
        ComposedCallProfile {
            continuations: Arc::new(vec![ComposedContinuationProfile {
                id,
                source_span: None,
                params: vec![NativeType::Bool],
                body: NativeExpr::Unit,
                completion_result: false,
            }]),
            entries: Arc::new(vec![id]),
            tail_entries: Arc::default(),
        }
    }

    fn chain() -> HashMap<usize, ComposedCallProfile> {
        let mut profiles = HashMap::from([(4, leaf(40))]);
        for target in (1..4).rev() {
            let mut profile = leaf(target as u64 * 10);
            profile.tail_entries =
                Arc::new(TailEntries::resolve(vec![target + 1], &profiles, |_| {}).unwrap());
            profiles.insert(target, profile);
        }
        profiles
    }

    #[test]
    fn cached_closure_rechecks_missing_targets_and_advertised_entries() {
        let mut profiles = chain();
        let mut last = profiles.remove(&4).unwrap();
        let resolve = |profiles: &HashMap<usize, ComposedCallProfile>| {
            TailEntries::resolve(vec![1], profiles, |_| {})
                .err()
                .unwrap()
                .to_string()
        };
        assert!(resolve(&profiles).contains("tail target 4 has no available suspension profile"));
        last.entries = Arc::new(vec![41]);
        profiles.insert(4, last);
        assert!(resolve(&profiles).contains("tail target 4 advertises absent continuation 41"));
    }

    #[test]
    fn replaced_descendant_discovers_new_edges_and_refreshed_capture_shapes() {
        let mut profiles = chain();
        let original = TailEntries::resolve(vec![1], &profiles, |_| {}).unwrap();
        let old_table = Arc::downgrade(&profiles[&3].tail_entries);
        let third = profiles.get_mut(&3).unwrap();
        Arc::make_mut(&mut third.tail_entries)
            .entries_mut()
            .insert(5, Arc::default());
        assert!(old_table.upgrade().is_none());
        let mut fifth = leaf(50);
        Arc::make_mut(&mut fifth.tail_entries)
            .entries_mut()
            .insert(1, Arc::default());
        profiles.insert(5, fifth);
        Arc::make_mut(&mut profiles.get_mut(&4).unwrap().continuations)[0]
            .params
            .push(NativeType::Float);
        let mut seen = Vec::new();
        let updated =
            TailEntries::resolve(vec![1, 2], &profiles, |node| seen.push(node.id)).unwrap();
        seen.sort_unstable();
        assert_eq!(seen, [10, 20, 30, 40, 50]);
        assert_eq!(original.entries()[&4].as_slice(), [(40, 1)]);
        assert_eq!(updated.entries()[&4].as_slice(), [(40, 2)]);
        assert_eq!(updated.entries()[&5].as_slice(), [(50, 1)]);
        assert_eq!(updated.entries().len(), 5);
    }

    #[test]
    fn recursive_capture_updates_preserve_only_unchanged_target_proofs() {
        let mut profiles = chain();
        let original = Arc::clone(&profiles[&1].tail_entries.covered[0].1);
        let first = profiles.get_mut(&1).unwrap();
        first.refresh_recursive_component_contract(&[2]);
        let resolved = TailEntries::resolve(vec![1], &profiles, |_| {}).unwrap();
        let proof = |table: &TailEntries| {
            Arc::clone(&table.covered.iter().find(|(id, _)| *id == 2).unwrap().1)
        };
        assert!(Arc::ptr_eq(&original, &proof(&resolved)));
        assert_eq!(resolved.entries()[&2].as_slice(), [(20, 1)]);

        let second = profiles.get_mut(&2).unwrap();
        Arc::make_mut(&mut second.continuations)[0]
            .params
            .push(NativeType::Float);
        let updated = TailEntries::resolve(vec![1], &profiles, |_| {}).unwrap();
        assert!(!Arc::ptr_eq(&original, &proof(&updated)));
        assert_eq!(updated.entries()[&2].as_slice(), [(20, 2)]);

        profiles
            .get_mut(&1)
            .unwrap()
            .refresh_recursive_component_contract(&[5]);
        assert!(TailEntries::resolve(vec![1], &profiles, |_| {}).is_err());
        profiles.insert(5, leaf(50));
        let expanded = TailEntries::resolve(vec![1], &profiles, |_| {}).unwrap();
        assert_eq!(expanded.entries()[&5].as_slice(), [(50, 1)]);
    }

    #[test]
    fn sibling_tail_calls_share_captures_until_one_refreshes() {
        let profiles = chain();
        let mut sibling = leaf(90);
        sibling.tail_entries = Arc::new(TailEntries::resolve(vec![1], &profiles, |_| {}).unwrap());
        let inherited = &profiles[&1].tail_entries.entries()[&2];
        assert!(Arc::ptr_eq(inherited, &sibling.tail_entries.entries()[&2]));
        sibling.refresh_recursive_component_contract(&[2]);
        let updated = &sibling.tail_entries.entries()[&2];
        assert!(!Arc::ptr_eq(inherited, updated));
        assert_eq!(updated.as_slice(), [(90, 1)]);
        assert_eq!(inherited.as_slice(), [(20, 1)]);
        assert!(Arc::ptr_eq(
            &profiles[&1].tail_entries.entries()[&3],
            &sibling.tail_entries.entries()[&3]
        ));
    }

    #[test]
    fn expanded_and_cached_tail_tables_have_identical_contracts() {
        let mut profiles = chain();
        let cached = TailEntries::resolve(vec![1], &profiles, |_| {}).unwrap();
        for profile in profiles.values_mut() {
            Arc::make_mut(&mut profile.tail_entries).entries_mut();
        }
        let expanded = TailEntries::resolve(vec![1], &profiles, |_| {}).unwrap();
        assert!(expanded == cached);
        assert_eq!(expanded.entries().len(), 4);
    }
}
