use std::sync::Arc;

use super::ManagedTypeDescriptor;

#[derive(Clone, Debug)]
pub(super) struct ObjectMetadata {
    pub(super) descriptor: Arc<ManagedTypeDescriptor>,
}

/// Page starts bound lookup to a small contiguous run of object headers.
/// Heap offsets fit in 32 bits and each object occupies at least one byte,
/// so the index costs four bytes per 128 bytes of addressed heap space.
const PAGE_BYTES: usize = 128;

#[derive(Clone, Debug, Default)]
pub(super) struct ObjectTable {
    pub(super) entries: Vec<(usize, ObjectMetadata)>,
    // First object starting at or after each page (including skipped pages).
    page_starts: Vec<u32>,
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
        self.page_starts.clear();
    }

    pub(super) fn shrink_for_reuse(&mut self) {
        self.entries.shrink_to(32);
        self.page_starts.shrink_to(4);
    }

    pub(super) fn retained_capacity_bytes(&self) -> usize {
        self.entries
            .capacity()
            .saturating_mul(std::mem::size_of::<(usize, ObjectMetadata)>())
            .saturating_add(
                self.page_starts
                    .capacity()
                    .saturating_mul(std::mem::size_of::<u32>()),
            )
    }

    #[inline]
    pub(super) fn get(&self, offset: &usize) -> Option<&ObjectMetadata> {
        self.index_of(*offset).map(|index| &self.entries[index].1)
    }

    #[inline]
    pub(super) fn index_of(&self, offset: usize) -> Option<usize> {
        let start = *self.page_starts.get(offset / PAGE_BYTES)? as usize;
        for (i, &(candidate, _)) in self.entries[start..].iter().enumerate() {
            if candidate >= offset {
                return (candidate == offset).then_some(start + i);
            }
        }
        None
    }

    pub(super) fn contains_key(&self, offset: &usize) -> bool {
        self.get(offset).is_some()
    }

    pub(super) fn insert(&mut self, offset: usize, metadata: ObjectMetadata) {
        debug_assert!(
            self.entries.last().is_none_or(|(prior, _)| *prior < offset),
            "managed objects must be appended in offset order"
        );
        let page = offset / PAGE_BYTES;
        if page >= self.page_starts.len() {
            self.page_starts.resize(page + 1, self.entries.len() as u32);
        }
        self.entries.push((offset, metadata));
    }

    pub(super) fn truncate_from(&mut self, offset: usize) {
        let retained = self
            .entries
            .partition_point(|(object_offset, _)| *object_offset < offset);
        self.entries.truncate(retained);
        let pages = self
            .entries
            .last()
            .map_or(0, |(last, _)| last / PAGE_BYTES + 1);
        self.page_starts.truncate(pages);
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
    fn page_index_preserves_table_semantics_across_truncation_and_clear() {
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

    #[test]
    fn page_index_rejects_gaps_and_rebuilds_after_rollback() {
        let mut table = ObjectTable::default();
        for offset in [0, 120, 128, 136, 1024] {
            table.insert(offset, metadata(1));
        }
        let snapshot = table.clone();
        table.truncate_from(136);
        table.insert(144, metadata(2));
        table.insert(520, metadata(3));
        for offset in 0..=1032 {
            assert_eq!(
                snapshot.contains_key(&offset),
                [0, 120, 128, 136, 1024].contains(&offset)
            );
            assert_eq!(
                table.contains_key(&offset),
                [0, 120, 128, 144, 520].contains(&offset)
            );
        }
        table.truncate_from(0);
        table.insert(8, metadata(4));
        assert!(table.contains_key(&8));
        assert!(!table.contains_key(&0));
    }
}
