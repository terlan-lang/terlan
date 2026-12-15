//! Owner-local immutable managed-type descriptor reuse.

use std::cell::RefCell;
use std::sync::Arc;

use super::{AllocationClass, ManagedTypeDescriptor, SemanticTypeId};

pub(super) const MAX_CACHED_SEQUENCE_DESCRIPTORS: usize = 64;
pub(super) const MAX_CACHED_SPECIALIZED_DESCRIPTORS: usize = 64;
// Keep the existing bound of 64 owner-local aggregate descriptors.
const AGGREGATE_SETS: usize = 16;
const AGGREGATE_WAYS: usize = 4;
type AggregateSet = [Option<Arc<ManagedTypeDescriptor>>; AGGREGATE_WAYS];

thread_local! {
    pub(super) static OWNER_DESCRIPTOR_CACHE: RefCell<OwnerDescriptorCache> =
        RefCell::new(OwnerDescriptorCache::default());
}

/// Immutable sequence layout retained by one shard-owner thread.
#[derive(Clone, Debug)]
pub(super) struct SequenceDescriptorCacheEntry {
    pub(super) semantic: SemanticTypeId,
    pub(super) size: usize,
    pub(super) allocation_class: AllocationClass,
    pub(super) descriptor: Arc<ManagedTypeDescriptor>,
}

/// Immutable specialized layout retained by one shard-owner thread.
#[derive(Clone, Debug)]
pub(super) struct SpecializedDescriptorCacheEntry {
    pub(super) semantic: SemanticTypeId,
    pub(super) size: usize,
    pub(super) alignment: usize,
    pub(super) allocation_class: AllocationClass,
    pub(super) representation: Box<[u8]>,
    pub(super) descriptor: Arc<ManagedTypeDescriptor>,
}

#[derive(Default)]
pub(super) struct OwnerDescriptorCache {
    pub(super) sequence: Vec<SequenceDescriptorCacheEntry>,
    pub(super) next_sequence: usize,
    pub(super) specialized: Vec<SpecializedDescriptorCacheEntry>,
    pub(super) next_specialized: usize,
    aggregate: [AggregateSet; AGGREGATE_SETS],
}

impl OwnerDescriptorCache {
    /// Select a set by prefix, then check the complete physical fingerprint.
    /// Eviction releases only the cache's handle. Live objects keep their own.
    pub(super) fn aggregate(
        &mut self,
        descriptor: &ManagedTypeDescriptor,
    ) -> Arc<ManagedTypeDescriptor> {
        let fingerprint = descriptor.fingerprint();
        let set = &mut self.aggregate[usize::from(fingerprint.bytes()[0]) % AGGREGATE_SETS];
        for local in set.iter().flatten() {
            if local.fingerprint() == fingerprint {
                return Arc::clone(local);
            }
        }
        let local = Arc::new(descriptor.clone());
        set.rotate_right(1);
        set[0] = Some(Arc::clone(&local));
        local
    }
}
