//! Resolve the complete tail-call contract without repeatedly expanding
//! an already closed subtree.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use super::{ComposedCallProfile, ComposedContinuationProfile};

type Captures = HashMap<usize, Vec<(u64, usize)>>;

/// Every resolved target is recorded, including transitive targets. The weak
/// references identify the precise child tables used during that traversal.
/// They do not own previous generations or participate in ABI equality.
#[derive(Clone, Default)]
pub(in crate::compiler::native_ir) struct TailEntries {
    entries: Captures,
    covered: Vec<(usize, Weak<Self>)>,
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

    /// Recursive component merging can add edges outside the original graph.
    /// Revisit every target until another complete traversal proves closure.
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
            let by_id = profile
                .continuations
                .iter()
                .map(|node| (node.id, node))
                .collect::<HashMap<_, _>>();
            let mut entries = Vec::with_capacity(profile.entries.len());
            for entry in profile.entries.iter() {
                let node = by_id.get(entry).copied().ok_or_else(|| {
                    format!("tail target {target} advertises absent continuation {entry}")
                })?;
                entries.push((*entry, node.params.len()));
                admit(node);
            }
            resolved.entries.insert(target, entries);
            let children = &profile.tail_entries;
            resolved.covered.push((target, Arc::downgrade(children)));
            // The parent queued the whole closure, including this target's
            // descendants. Only a changed child table can introduce more
            // edges. The Weak keeps its allocation identity unambiguous.
            if previous.is_some_and(|prior: &Weak<Self>| prior.as_ptr() == Arc::as_ptr(children)) {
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
impl From<Captures> for TailEntries {
    fn from(entries: Captures) -> Self {
        Self {
            entries,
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
            .insert(5, vec![]);
        assert!(old_table.upgrade().is_none());
        let mut fifth = leaf(50);
        Arc::make_mut(&mut fifth.tail_entries)
            .entries_mut()
            .insert(1, vec![]);
        profiles.insert(5, fifth);
        Arc::make_mut(&mut profiles.get_mut(&4).unwrap().continuations)[0]
            .params
            .push(NativeType::Float);
        let mut seen = Vec::new();
        let updated =
            TailEntries::resolve(vec![1, 2], &profiles, |node| seen.push(node.id)).unwrap();
        seen.sort_unstable();
        assert_eq!(seen, [10, 20, 30, 40, 50]);
        assert_eq!(original.entries()[&4], [(40, 1)]);
        assert_eq!(updated.entries()[&4], [(40, 2)]);
        assert_eq!(updated.entries()[&5], [(50, 1)]);
        assert_eq!(updated.entries().len(), 5);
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
