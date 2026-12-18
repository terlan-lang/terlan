//! Pointer encoding and relocation helpers for actor-local heaps.

use super::{
    ActorHeap, ManagedMemoryError, ManagedTypeDescriptor, ObjectTable, SequenceSource, TvmRef,
    INITIAL_HEAP_BYTES, NEXT_HEAP_TOKEN, OFFSET_MASK, TOKEN_RESERVATION_SIZE, TOKEN_SHIFT,
};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use bytes::Bytes;

const NATIVE_SLICE_ALLOCATION_RESERVE_BYTES: usize = 8 * 1024 * 1024;

/// Soft and hard actor-local managed-heap limits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeapLimits {
    pub soft_bytes: usize,
    pub hard_bytes: usize,
}

/// Observable result of one completed actor-local collection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CollectionStats {
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub objects_before: usize,
    pub objects_after: usize,
    pub work_bytes: usize,
}

impl HeapLimits {
    /// Validates nonzero ordered actor-local heap limits.
    pub fn new(soft_bytes: usize, hard_bytes: usize) -> Result<Self, ManagedMemoryError> {
        if soft_bytes == 0 || soft_bytes > hard_bytes || hard_bytes > OFFSET_MASK {
            return Err(ManagedMemoryError::AllocationLimitExceeded);
        }
        Ok(Self {
            soft_bytes,
            hard_bytes,
        })
    }
}

/// External payloads are charged per live header, even when storage is shared.
#[derive(Clone, Debug, Default)]
pub(super) struct ExternalSequences {
    values: BTreeMap<usize, Bytes>,
    bytes: usize,
}

impl ExternalSequences {
    /// Transfer sequences whose live headers keep their original offsets.
    pub(super) fn copy_prefix(&mut self, source: &Self, end: usize) {
        for (&offset, value) in source.values.range(..end) {
            self.insert(offset, value.clone());
        }
    }

    /// Borrows out-of-line bytes for an exact object start.
    pub(super) fn get(&self, offset: &usize) -> Option<&Bytes> {
        self.values.get(offset)
    }

    /// New objects and relocated survivors each have a unique, budgeted offset.
    pub(super) fn insert(&mut self, offset: usize, value: Bytes) {
        self.bytes += value.len();
        let previous = self.values.insert(offset, value);
        debug_assert!(previous.is_none());
    }

    /// Release only the suffix discarded by an allocation or mailbox rollback.
    pub(super) fn truncate_from(&mut self, start: usize) {
        while let Some(entry) = self.values.last_entry() {
            if *entry.key() < start {
                break;
            }
            self.bytes -= entry.remove().len();
        }
    }

    /// Release all storage and charges before reusing the heap.
    pub(super) fn clear(&mut self) {
        self.values.clear();
        self.bytes = 0;
    }
}

impl ActorHeap {
    /// Check the aligned end of a new allocation against all retained payload.
    pub(super) fn check_payload_limit(&self, end: usize) -> Result<(), ManagedMemoryError> {
        let remaining = self
            .limits
            .hard_bytes
            .saturating_sub(self.external_sequences.bytes);
        if end > remaining || end > OFFSET_MASK {
            return Err(ManagedMemoryError::AllocationLimitExceeded);
        }
        Ok(())
    }

    /// Includes both semispace padding and separately owned sequence storage.
    pub(in crate::runtime::native_image::managed) fn payload_bytes(&self) -> usize {
        self.space.len() + self.external_sequences.bytes
    }

    /// Reports whether allocation has crossed the actor's adaptive collection
    /// threshold. A live set above the configured soft floor receives bounded
    /// growth room instead of being recopied at every subsequent safepoint.
    pub fn should_collect(&self) -> bool {
        self.payload_bytes() >= self.next_collection_bytes
    }

    /// Gives a surviving live set proportional room before its next copy.
    pub(super) fn adapt_collection_threshold(&mut self) {
        let reserve = NATIVE_SLICE_ALLOCATION_RESERVE_BYTES.min(self.limits.hard_bytes / 4);
        let ceiling = self
            .limits
            .hard_bytes
            .saturating_sub(reserve)
            .max(self.limits.soft_bytes);
        self.next_collection_bytes = self
            .payload_bytes()
            .saturating_mul(2)
            .max(self.limits.soft_bytes)
            .min(ceiling);
    }

    /// Restores the configured floor when an actor heap becomes empty.
    pub(super) fn reset_collection_threshold(&mut self) {
        self.next_collection_bytes = self.limits.soft_bytes;
    }

    /// Allocates one sequence header backed by immutable external bytes.
    pub(in crate::runtime::native_image::managed) fn allocate_external_sequence_storage<T>(
        &mut self,
        descriptor: Arc<ManagedTypeDescriptor>,
        source: SequenceSource<'_>,
    ) -> Result<TvmRef<T>, ManagedMemoryError> {
        let length = match &source {
            SequenceSource::Borrowed(value) => value.len(),
            SequenceSource::Shared(value) => value.len(),
        };
        let offset = align_up(self.space.len(), descriptor.alignment())?;
        let end = offset
            .checked_add(descriptor.size())
            .and_then(|end| end.checked_add(length))
            .ok_or(ManagedMemoryError::AllocationLimitExceeded)?;
        self.check_payload_limit(end)?;
        let header = u64::try_from(length)
            .map_err(|_| ManagedMemoryError::InvalidSequenceLength)?
            .to_le_bytes();
        let value = match source {
            SequenceSource::Borrowed(value) => Bytes::copy_from_slice(value),
            SequenceSource::Shared(value) => value,
        };
        let reference = self.allocate_reference_free_parts(descriptor, &[&header])?;
        self.external_sequences.insert(offset, value);
        Ok(reference)
    }

    /// Returns immutable out-of-line sequence bytes for one exact live reference.
    pub(crate) fn external_sequence_bytes<T>(
        &self,
        reference: TvmRef<T>,
    ) -> Result<Option<&Bytes>, ManagedMemoryError> {
        let offset = self.resolve_offset(reference)?;
        Ok(self.external_sequences.get(&offset))
    }

    /// Draws a fresh generation from an owner-local reservation.
    ///
    /// The global allocator is touched only once per block, avoiding cache-line
    /// contention when independent shards reset request heaps concurrently.
    pub(super) fn next_reuse_token(&mut self) -> u32 {
        loop {
            if self.reserved_tokens_remaining == 0 {
                self.next_reserved_token =
                    NEXT_HEAP_TOKEN.fetch_add(TOKEN_RESERVATION_SIZE, Ordering::Relaxed);
                self.reserved_tokens_remaining = TOKEN_RESERVATION_SIZE;
            }
            let token = self.next_reserved_token;
            self.next_reserved_token = self.next_reserved_token.wrapping_add(1);
            self.reserved_tokens_remaining -= 1;
            if token != 0 {
                return token;
            }
        }
    }

    /// Releases actor-specific cache high-water storage before cross-actor pooling.
    pub(crate) fn reclaim_for_pool(&mut self) {
        self.reclaim_for_reuse();
        self.space
            .shrink_to(INITIAL_HEAP_BYTES.min(self.limits.soft_bytes));
        self.objects.shrink_for_reuse();
        self.reuse_underutilized_count = 0;
    }

    /// Returns host allocation capacity retained by this reusable heap.
    pub(crate) fn retained_capacity_bytes(&self) -> usize {
        self.space
            .capacity()
            .saturating_add(self.objects.retained_capacity_bytes())
    }
}

/// Returns a fresh nonzero heap-generation token.
pub(super) fn next_token() -> u32 {
    loop {
        let token = NEXT_HEAP_TOKEN.fetch_add(1, Ordering::Relaxed);
        if token != 0 {
            return token;
        }
    }
}

/// Aligns one semispace cursor without overflow.
pub(super) fn align_up(value: usize, alignment: usize) -> Result<usize, ManagedMemoryError> {
    value
        .checked_add(alignment - 1)
        .map(|aligned| aligned & !(alignment - 1))
        .ok_or(ManagedMemoryError::AllocationLimitExceeded)
}

/// Encodes a heap-generation token and semispace offset into one reference.
pub(super) fn reference_with_token<T>(
    token: u32,
    offset: usize,
) -> Result<TvmRef<T>, ManagedMemoryError> {
    let low = offset
        .checked_add(1)
        .filter(|value| *value <= OFFSET_MASK)
        .ok_or(ManagedMemoryError::AllocationLimitExceeded)?;
    let encoded = ((token as usize) << TOKEN_SHIFT) | low;
    NonZeroUsize::new(encoded)
        .map(TvmRef::from_encoded)
        .ok_or(ManagedMemoryError::UnknownReference)
}

/// Reads one pointer-width reference field from an object payload.
pub(super) fn read_reference(space: &[u8], offset: usize) -> Result<usize, ManagedMemoryError> {
    let bytes: [u8; std::mem::size_of::<usize>()] = space
        .get(offset..offset + std::mem::size_of::<usize>())
        .ok_or(ManagedMemoryError::CorruptedRelocationMetadata)?
        .try_into()
        .map_err(|_| ManagedMemoryError::CorruptedRelocationMetadata)?;
    Ok(usize::from_le_bytes(bytes))
}

/// Writes one pointer-width reference field into an object payload.
pub(super) fn write_reference(
    space: &mut [u8],
    offset: usize,
    encoded: usize,
) -> Result<(), ManagedMemoryError> {
    let destination = space
        .get_mut(offset..offset + std::mem::size_of::<usize>())
        .ok_or(ManagedMemoryError::CorruptedRelocationMetadata)?;
    destination.copy_from_slice(&encoded.to_le_bytes());
    Ok(())
}

/// Resolves only exact, live object starts from the previous semispace.
pub(super) fn forwarded_offset(
    old_objects: &ObjectTable,
    forwarding: &[u32],
    offset: usize,
) -> Result<usize, ManagedMemoryError> {
    old_objects
        .index_of(offset)
        .and_then(|index| forwarding.get(index))
        .copied()
        .filter(|destination| *destination != u32::MAX)
        .map(|destination| destination as usize)
        .ok_or(ManagedMemoryError::CorruptedRelocationMetadata)
}

/// Rewrites every copied managed field using the completed relocation table.
pub(super) fn relocate_object_fields(
    space: &mut [u8],
    old_token: u32,
    new_token: u32,
    old_objects: &ObjectTable,
    forwarding: &[u32],
    prefix_end: usize,
) -> Result<(), ManagedMemoryError> {
    for ((_, metadata), &destination) in old_objects.entries.iter().zip(forwarding) {
        if destination == u32::MAX {
            continue;
        }
        let object_offset = destination as usize;
        for reference_offset in metadata.descriptor.reference_offsets() {
            let encoded = read_reference(space, object_offset + reference_offset)?;
            if (encoded >> TOKEN_SHIFT) as u32 != old_token {
                return Err(ManagedMemoryError::CorruptedRelocationMetadata);
            }
            let old_offset = (encoded & OFFSET_MASK)
                .checked_sub(1)
                .ok_or(ManagedMemoryError::CorruptedRelocationMetadata)?;
            // Tracing already checked every target against exact object starts.
            // The copied prefix has no holes. Its offsets are unchanged, but
            // references into it still need the new generation token.
            let new_offset = if old_offset < prefix_end {
                old_offset
            } else {
                forwarded_offset(old_objects, forwarding, old_offset)?
            };
            let relocated = reference_with_token::<()>(new_token, new_offset)?;
            write_reference(
                space,
                object_offset + reference_offset,
                relocated.encoded().get(),
            )?;
        }
    }
    Ok(())
}
