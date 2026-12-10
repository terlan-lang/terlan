use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::ManagedTypeDescriptor;

#[derive(Clone, Debug)]
pub(super) struct ObjectMetadata {
    pub(super) descriptor: Arc<ManagedTypeDescriptor>,
}

/// Offset-ordered metadata for append-only semispace objects.
///
/// Managed allocation is monotonic until collection or rollback, so a tree
/// node per object only adds allocator traffic to the actor hot path. A compact
/// vector preserves ordered lookup and precise traversal without per-object
/// host allocations.
const LOOKUP_CACHE_SLOTS: usize = 4;

#[derive(Debug)]
pub(super) struct ObjectTable {
    pub(super) entries: Vec<(usize, ObjectMetadata)>,
    cached_indices: [AtomicUsize; LOOKUP_CACHE_SLOTS],
}

impl Clone for ObjectTable {
    fn clone(&self) -> Self {
        Self {
            entries: self.entries.clone(),
            cached_indices: std::array::from_fn(|index| {
                AtomicUsize::new(self.cached_indices[index].load(Ordering::Relaxed))
            }),
        }
    }
}

impl Default for ObjectTable {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            cached_indices: std::array::from_fn(|_| AtomicUsize::new(usize::MAX)),
        }
    }
}

impl ObjectTable {
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.clear_lookup_cache();
    }

    pub(super) fn get(&self, offset: &usize) -> Option<&ObjectMetadata> {
        let cache = &self.cached_indices[Self::cache_slot(*offset)];
        let cached_index = cache.load(Ordering::Relaxed);
        if let Some((cached_offset, metadata)) = self.entries.get(cached_index) {
            if cached_offset == offset {
                return Some(metadata);
            }
        }
        if let Some((last_offset, metadata)) = self.entries.last() {
            if last_offset == offset {
                return Some(metadata);
            }
        }
        let index = self
            .entries
            .binary_search_by_key(offset, |(object_offset, _)| *object_offset)
            .ok()?;
        cache.store(index, Ordering::Relaxed);
        Some(&self.entries[index].1)
    }

    pub(super) fn contains_key(&self, offset: &usize) -> bool {
        self.get(offset).is_some()
    }

    pub(super) fn insert(&mut self, offset: usize, metadata: ObjectMetadata) {
        debug_assert!(
            self.entries.last().is_none_or(|(prior, _)| *prior < offset),
            "managed objects must be appended in offset order"
        );
        self.entries.push((offset, metadata));
    }

    pub(super) fn truncate_from(&mut self, offset: usize) {
        let retained = self
            .entries
            .partition_point(|(object_offset, _)| *object_offset < offset);
        self.entries.truncate(retained);
        self.clear_lookup_cache();
    }

    fn cache_slot(offset: usize) -> usize {
        (offset / std::mem::size_of::<usize>()) & (LOOKUP_CACHE_SLOTS - 1)
    }

    fn clear_lookup_cache(&self) {
        for cached in &self.cached_indices {
            cached.store(usize::MAX, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::native_image::managed::{AllocationClass, SemanticTypeId};

    fn metadata(seed: u8) -> ObjectMetadata {
        ObjectMetadata {
            descriptor: Arc::new(
                ManagedTypeDescriptor::new(
                    SemanticTypeId::from_bytes([seed; 16]),
                    8,
                    8,
                    Vec::new(),
                    AllocationClass::Young,
                )
                .expect("test descriptor is valid"),
            ),
        }
    }

    #[test]
    fn lookup_cache_preserves_table_semantics_across_truncation_and_clear() {
        let mut table = ObjectTable::default();
        for index in 0_u8..6 {
            table.insert(usize::from(index) * 8, metadata(index));
        }

        for offset in [0, 8, 16, 24, 0, 8, 16, 24] {
            assert!(table.get(&offset).is_some());
        }
        assert!(table.get(&40).is_some());
        assert!(table.get(&41).is_none());

        table.truncate_from(24);
        assert!(table.get(&16).is_some());
        assert!(table.get(&24).is_none());

        table.clear();
        assert!(table.is_empty());
        assert!(table.get(&0).is_none());
    }
}
