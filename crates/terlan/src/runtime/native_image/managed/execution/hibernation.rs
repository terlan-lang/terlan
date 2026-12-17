use super::ManagedExecutionRuntime;
use super::{ManagedRoot, PendingManagedCaptures};
use crate::runtime::native_image::managed::CollectionStats;

/// Account for payload and tracing metadata against the admitted actor limit.
fn collection_work_budget(limits: super::HeapLimits) -> usize {
    limits.hard_bytes.saturating_mul(2)
}

impl ManagedExecutionRuntime {
    /// External resources can grow independently of the managed heap threshold.
    pub(crate) fn collect_resource_roots<'a>(
        &mut self,
        owner: u64,
        captures: impl Iterator<Item = &'a mut PendingManagedCaptures>,
    ) -> Result<std::collections::BTreeSet<u64>, String> {
        self.hibernate_owner_with_continuation_stack(owner, &mut captures.collect::<Vec<_>>())?;
        self.heap_ref(owner)?.live_resource_ids(&self.layouts)
    }

    /// Collects one actor while retaining every frame in its VM-owned
    /// completion stack as a precise root set.
    pub(crate) fn collect_owner_with_continuation_stack<'a>(
        &mut self,
        owner_id: u64,
        pending: impl Iterator<Item = &'a mut PendingManagedCaptures>,
    ) -> Result<Option<CollectionStats>, String> {
        if !self
            .heaps
            .get(&owner_id)
            .is_some_and(super::ActorHeap::should_collect)
        {
            return Ok(None);
        }
        // Most safepoints do not collect. Walk the completion stack only
        // when its captures must be traced and rewritten after relocation.
        let mut roots = pending.collect::<Vec<_>>();
        self.hibernate_owner_with_continuation_stack(owner_id, &mut roots)
    }

    /// Precisely compacts one live actor to parked continuation and mailbox roots.
    #[cfg(test)]
    pub(crate) fn hibernate_owner(
        &mut self,
        owner_id: u64,
        pending: Option<&mut PendingManagedCaptures>,
    ) -> Result<Option<CollectionStats>, String> {
        let mut stack = pending.into_iter().collect::<Vec<_>>();
        self.hibernate_owner_with_continuation_stack(owner_id, &mut stack)
    }

    fn hibernate_owner_with_continuation_stack(
        &mut self,
        owner_id: u64,
        pending: &mut [&mut PendingManagedCaptures],
    ) -> Result<Option<CollectionStats>, String> {
        if pending
            .iter()
            .any(|captures| captures.owner.get() != owner_id)
        {
            return Err(format!(
                "error[managed_execution.hibernate_owner]: continuation roots do not belong to actor {owner_id}"
            ));
        }
        let Some(mut heap) = self.heaps.remove(&owner_id) else {
            if !pending.is_empty() {
                return Err(format!(
                    "error[managed_execution.hibernate_heap]: actor {owner_id} has continuation roots but no managed heap"
                ));
            }
            return Ok(None);
        };

        let pending_root_count = pending
            .iter()
            .map(|captures| captures.continuation.captures().len())
            .sum::<usize>();
        let mut fragment_ids = self
            .mailbox_fragments
            .iter()
            .filter_map(|(fragment_id, fragment)| {
                (fragment.receiver().get() == owner_id).then_some(*fragment_id)
            })
            .collect::<Vec<_>>();
        fragment_ids.sort_unstable();
        let mut roots = Vec::<ManagedRoot>::with_capacity(pending_root_count + fragment_ids.len());
        for captures in pending.iter() {
            roots.extend_from_slice(captures.continuation.captures());
        }
        for fragment_id in &fragment_ids {
            roots.push(
                self.mailbox_fragments
                    .get(fragment_id)
                    .expect("collected fragment identity remains registered")
                    .root()
                    .clone(),
            );
        }

        let work_budget = collection_work_budget(self.limits);
        let collection = match heap.collect(&mut roots, work_budget) {
            Ok(collection) => collection,
            Err(error) => {
                self.heaps.insert(owner_id, heap);
                return Err(format!(
                    "error[managed_execution.hibernate_collection]: {error} (work budget {work_budget} bytes, heap limit {} bytes)", self.limits.hard_bytes
                ));
            }
        };
        let mut root_offset = 0_usize;
        for captures in pending.iter_mut() {
            let count = captures.continuation.captures().len();
            captures
                .continuation
                .captures_mut()
                .clone_from_slice(&roots[root_offset..root_offset.saturating_add(count)]);
            root_offset = root_offset.saturating_add(count);
        }
        for (offset, fragment_id) in fragment_ids.iter().enumerate() {
            self.mailbox_fragments
                .get_mut(fragment_id)
                .expect("collected fragment identity remains registered")
                .roots_mut()[0] = roots[pending_root_count + offset].clone();
        }
        self.heaps.insert(owner_id, heap);
        Ok(Some(collection))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{HeapLimits, DEFAULT_HARD_HEAP_BYTES},
        collection_work_budget,
    };

    #[test]
    fn collection_budget_tracks_the_configured_heap_without_changing_defaults() {
        let default = HeapLimits::new(1024, DEFAULT_HARD_HEAP_BYTES).unwrap();
        assert_eq!(collection_work_budget(default), 128 * 1024 * 1024);
        for hard in [4096, 256 * 1024 * 1024] {
            let limits = HeapLimits::new(1024, hard).unwrap();
            assert_eq!(collection_work_budget(limits), 2 * hard);
        }
    }

    #[test]
    fn safepoint_traces_every_frame_only_when_collection_is_due() {
        use super::super::{ManagedExecutionRuntime, TvmBoundaryType};

        let owner = 41;
        let mut runtime = ManagedExecutionRuntime::runtime_default().unwrap();
        runtime.limits = HeapLimits::new(1024, 8192).unwrap();
        runtime.allocate_string_value(owner, "garbage").unwrap();
        let types = [TvmBoundaryType::String];
        let mut frames = ["current", "completion"].map(|text| {
            let word = runtime.allocate_string_value(owner, text).unwrap();
            let (_, captured) = runtime
                .park_continuation_captures(owner, 1, &types, &[word])
                .unwrap();
            captured.unwrap()
        });
        let mut visited = 0;
        let skipped = runtime
            .collect_owner_with_continuation_stack(
                owner,
                frames.iter_mut().inspect(|_| visited += 1),
            )
            .unwrap();
        assert!(skipped.is_none());
        assert_eq!(visited, 0);
        runtime
            .allocate_string_value(owner, &"x".repeat(1024))
            .unwrap();
        let stats = runtime
            .collect_owner_with_continuation_stack(
                owner,
                frames.iter_mut().inspect(|_| visited += 1),
            )
            .unwrap()
            .expect("heap reached its soft limit");
        assert_eq!(visited, 2);
        assert_eq!(stats.objects_after, 2);
        for (frame, expected) in frames.into_iter().zip(["current", "completion"]) {
            let words = runtime
                .restore_continuation_captures(owner, 1, &types, &[], Some(frame))
                .unwrap();
            assert_eq!(
                runtime.materialize_string_value(owner, words[0]).unwrap(),
                expected
            );
        }
    }
}
