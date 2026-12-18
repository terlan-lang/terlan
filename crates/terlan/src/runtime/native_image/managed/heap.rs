//! Actor-local bump allocation and precise semispace collection.

use std::collections::{HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::AtomicU32;
use std::sync::Arc;

use bytes::Bytes;

use super::{
    ActorId, AllocationClass, ManagedMailboxFragment, ManagedMemoryError, ManagedRoot,
    ManagedTypeDescriptor, RootLocation, SemanticTypeId, TvmRef,
};

#[path = "heap/descriptor_cache.rs"]
mod descriptor_cache;
#[path = "heap/introspection.rs"]
mod introspection;
#[path = "heap/object_table.rs"]
mod object_table;
#[path = "heap/support.rs"]
mod support;
use descriptor_cache::{
    SequenceDescriptorCacheEntry, SpecializedDescriptorCacheEntry, MAX_CACHED_SEQUENCE_DESCRIPTORS,
    MAX_CACHED_SPECIALIZED_DESCRIPTORS, OWNER_DESCRIPTOR_CACHE,
};
use object_table::{ObjectMetadata, ObjectTable};
use support::{
    align_up, next_token, read_reference, reference_with_token, relocate_object_fields,
    write_reference, ExternalSequences,
};
pub use support::{CollectionStats, HeapLimits};

const TOKEN_SHIFT: usize = 32;
const OFFSET_MASK: usize = u32::MAX as usize;
const METADATA_WORK_BYTES: usize = 32;
const INITIAL_HEAP_BYTES: usize = 8 * 1024;
const MAX_RETAINED_REUSE_BYTES: usize = 256 * 1024;
const REUSE_UNDERUTILIZED_BYTES: usize = 64 * 1024;
const REUSE_UNDERUTILIZED_LIMIT: u8 = 8;
const TOKEN_RESERVATION_SIZE: u32 = 1_024;
static NEXT_HEAP_TOKEN: AtomicU32 = AtomicU32::new(1);

/// Borrowed payloads are copied only after the actor passes its quota check.
pub(super) enum SequenceSource<'a> {
    Borrowed(&'a [u8]),
    Shared(Bytes),
}

/// Independently collectible managed heap owned by exactly one actor.
#[derive(Debug)]
pub struct ActorHeap {
    owner: ActorId,
    token: u32,
    next_reserved_token: u32,
    reserved_tokens_remaining: u32,
    latest_retired_token: Option<u32>,
    retired_tokens: HashSet<u32>,
    limits: HeapLimits,
    next_collection_bytes: usize,
    space: Vec<u8>,
    objects: ObjectTable,
    external_sequences: ExternalSequences,
    collections: u64,
    reuse_underutilized_count: u8,
}

impl ActorHeap {
    /// Returns bounded identity details for managed-boundary diagnostics.
    pub(crate) fn diagnostic_identity(&self) -> (u64, u32, Option<u32>) {
        (self.owner.get(), self.token, self.latest_retired_token)
    }

    /// Creates an empty actor-local bump-allocation heap.
    pub fn new(owner: ActorId, limits: HeapLimits) -> Result<Self, ManagedMemoryError> {
        if usize::BITS != 64 {
            return Err(ManagedMemoryError::UnsupportedPointerWidth);
        }
        Ok(Self {
            owner,
            token: next_token(),
            next_reserved_token: 0,
            reserved_tokens_remaining: 0,
            latest_retired_token: None,
            retired_tokens: HashSet::new(),
            limits,
            next_collection_bytes: limits.soft_bytes,
            space: Vec::with_capacity(limits.soft_bytes.min(INITIAL_HEAP_BYTES)),
            objects: ObjectTable::default(),
            external_sequences: ExternalSequences::default(),
            collections: 0,
            reuse_underutilized_count: 0,
        })
    }

    /// Returns the actor that exclusively owns this heap.
    pub fn owner(&self) -> ActorId {
        self.owner
    }

    /// Returns currently occupied semispace bytes, including alignment padding.
    pub fn allocated_bytes(&self) -> usize {
        self.space.len()
    }

    /// Returns the number of currently allocated objects.
    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    /// Returns the number of completed moving collections.
    pub fn collection_count(&self) -> u64 {
        self.collections
    }

    /// Rolls back append-only allocations when a compound allocation fails.
    pub(super) fn with_allocation_transaction<T, E>(
        &mut self,
        allocate: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E> {
        let space_len = self.space.len();
        match allocate(self) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.space.truncate(space_len);
                self.objects.truncate_from(space_len);
                self.external_sequences.truncate_from(space_len);
                Err(error)
            }
        }
    }

    /// Bump-allocates one immutable object with an exact precise reference map.
    pub fn allocate<T>(
        &mut self,
        descriptor: Arc<ManagedTypeDescriptor>,
        payload: &[u8],
        references: &[(usize, TvmRef<()>)],
    ) -> Result<TvmRef<T>, ManagedMemoryError> {
        if payload.len() != descriptor.size() {
            return Err(ManagedMemoryError::LayoutMismatch);
        }
        self.allocate_initialized(descriptor, references, |destination| {
            destination.copy_from_slice(payload);
            Ok(())
        })
    }

    /// Bump-allocates one immutable object directly into its final heap slot.
    pub(super) fn allocate_initialized<T>(
        &mut self,
        descriptor: Arc<ManagedTypeDescriptor>,
        references: &[(usize, TvmRef<()>)],
        initialize: impl FnOnce(&mut [u8]) -> Result<(), ManagedMemoryError>,
    ) -> Result<TvmRef<T>, ManagedMemoryError> {
        let expected_offsets = descriptor.reference_offsets();
        if references.len() != expected_offsets.len()
            || references
                .iter()
                .zip(expected_offsets)
                .any(|((supplied, _), expected)| supplied != expected)
        {
            return Err(ManagedMemoryError::InvalidReferenceMap);
        }
        for (_, reference) in references {
            self.resolve_offset(*reference)?;
        }
        let original_len = self.space.len();
        let offset = align_up(original_len, descriptor.alignment())?;
        let end = offset
            .checked_add(descriptor.size())
            .ok_or(ManagedMemoryError::AllocationLimitExceeded)?;
        self.check_payload_limit(end)?;
        self.space.resize(end, 0);
        if let Err(error) = initialize(&mut self.space[offset..end]) {
            self.space.truncate(original_len);
            return Err(error);
        }
        for (reference_offset, reference) in references {
            if let Err(error) = write_reference(
                &mut self.space,
                offset + reference_offset,
                reference.encoded().get(),
            ) {
                self.space.truncate(original_len);
                return Err(error);
            }
        }
        self.objects.insert(offset, ObjectMetadata { descriptor });
        self.reference_for_offset(offset)
    }

    /// Bump-allocates a reference-free object from borrowed byte parts.
    pub(super) fn allocate_reference_free_parts<T>(
        &mut self,
        descriptor: Arc<ManagedTypeDescriptor>,
        parts: &[&[u8]],
    ) -> Result<TvmRef<T>, ManagedMemoryError> {
        if !descriptor.reference_offsets().is_empty() {
            return Err(ManagedMemoryError::InvalidReferenceMap);
        }
        let payload_size = parts.iter().try_fold(0_usize, |size, part| {
            size.checked_add(part.len())
                .ok_or(ManagedMemoryError::AllocationLimitExceeded)
        })?;
        if payload_size != descriptor.size() {
            return Err(ManagedMemoryError::LayoutMismatch);
        }
        let offset = align_up(self.space.len(), descriptor.alignment())?;
        let end = offset
            .checked_add(payload_size)
            .ok_or(ManagedMemoryError::AllocationLimitExceeded)?;
        self.check_payload_limit(end)?;
        self.space.resize(offset, 0);
        for part in parts {
            self.space.extend_from_slice(part);
        }
        self.objects.insert(offset, ObjectMetadata { descriptor });
        self.reference_for_offset(offset)
    }

    /// Bump-allocates a reference-free object from fixed bytes and ranges
    /// already owned by this heap. Offset ranges remain valid when reserving
    /// the destination relocates the backing `Vec`.
    pub(super) fn allocate_reference_free_ranges<T>(
        &mut self,
        descriptor: Arc<ManagedTypeDescriptor>,
        prefix: &[u8],
        ranges: &[Range<usize>],
    ) -> Result<TvmRef<T>, ManagedMemoryError> {
        if !descriptor.reference_offsets().is_empty() {
            return Err(ManagedMemoryError::InvalidReferenceMap);
        }
        let original_len = self.space.len();
        let payload_size = ranges.iter().try_fold(prefix.len(), |size, range| {
            if range.start > range.end || range.end > original_len {
                return Err(ManagedMemoryError::UnknownReference);
            }
            size.checked_add(range.len())
                .ok_or(ManagedMemoryError::AllocationLimitExceeded)
        })?;
        if payload_size != descriptor.size() {
            return Err(ManagedMemoryError::LayoutMismatch);
        }
        let offset = align_up(original_len, descriptor.alignment())?;
        let end = offset
            .checked_add(payload_size)
            .ok_or(ManagedMemoryError::AllocationLimitExceeded)?;
        self.check_payload_limit(end)?;
        self.space.reserve(end.saturating_sub(original_len));
        self.space.resize(offset, 0);
        self.space.extend_from_slice(prefix);
        for range in ranges {
            self.space.extend_from_within(range.clone());
        }
        self.objects.insert(offset, ObjectMetadata { descriptor });
        self.reference_for_offset(offset)
    }

    /// Bump-allocates a reference-free object from fixed byte parts followed
    /// by ranges already owned by this heap.
    pub(super) fn allocate_reference_free_parts_ranges<T>(
        &mut self,
        descriptor: Arc<ManagedTypeDescriptor>,
        parts: &[&[u8]],
        ranges: &[Range<usize>],
    ) -> Result<TvmRef<T>, ManagedMemoryError> {
        if !descriptor.reference_offsets().is_empty() {
            return Err(ManagedMemoryError::InvalidReferenceMap);
        }
        let original_len = self.space.len();
        let fixed_size = parts.iter().try_fold(0_usize, |size, part| {
            size.checked_add(part.len())
                .ok_or(ManagedMemoryError::AllocationLimitExceeded)
        })?;
        let payload_size = ranges.iter().try_fold(fixed_size, |size, range| {
            if range.start > range.end || range.end > original_len {
                return Err(ManagedMemoryError::UnknownReference);
            }
            size.checked_add(range.len())
                .ok_or(ManagedMemoryError::AllocationLimitExceeded)
        })?;
        if payload_size != descriptor.size() {
            return Err(ManagedMemoryError::LayoutMismatch);
        }
        let offset = align_up(original_len, descriptor.alignment())?;
        let end = offset
            .checked_add(payload_size)
            .ok_or(ManagedMemoryError::AllocationLimitExceeded)?;
        self.check_payload_limit(end)?;
        self.space.reserve(end.saturating_sub(original_len));
        self.space.resize(offset, 0);
        for part in parts {
            self.space.extend_from_slice(part);
        }
        for range in ranges {
            self.space.extend_from_within(range.clone());
        }
        self.objects.insert(offset, ObjectMetadata { descriptor });
        self.reference_for_offset(offset)
    }

    /// Returns the absolute payload range for one validated heap reference.
    pub(super) fn payload_range<T>(
        &self,
        value: TvmRef<T>,
    ) -> Result<Range<usize>, ManagedMemoryError> {
        let offset = self.decode_reference_offset(value.erase().encoded().get())?;
        let size = self
            .objects
            .get(&offset)
            .ok_or(ManagedMemoryError::UnknownReference)?
            .descriptor
            .size();
        Ok(offset..offset + size)
    }

    /// Localizes an image-shared aggregate descriptor on the shard owner thread.
    pub(super) fn allocate_shared_aggregate<T>(
        &mut self,
        descriptor: &Arc<ManagedTypeDescriptor>,
        references: &[(usize, TvmRef<()>)],
        initialize: impl FnOnce(&mut [u8]) -> Result<(), ManagedMemoryError>,
    ) -> Result<TvmRef<T>, ManagedMemoryError> {
        let local = OWNER_DESCRIPTOR_CACHE.with(|cache| cache.borrow_mut().aggregate(descriptor));
        self.allocate_initialized(local, references, initialize)
    }

    /// Reuses immutable sequence layouts by semantic identity and byte size.
    pub(super) fn sequence_descriptor(
        &mut self,
        semantic: SemanticTypeId,
        size: usize,
        allocation_class: AllocationClass,
    ) -> Result<Arc<ManagedTypeDescriptor>, ManagedMemoryError> {
        OWNER_DESCRIPTOR_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if let Some(entry) = cache.sequence.iter().find(|entry| {
                entry.semantic == semantic
                    && entry.size == size
                    && entry.allocation_class == allocation_class
            }) {
                return Ok(Arc::clone(&entry.descriptor));
            }
            let descriptor = Arc::new(ManagedTypeDescriptor::new(
                semantic,
                size,
                8,
                Vec::new(),
                allocation_class,
            )?);
            let entry = SequenceDescriptorCacheEntry {
                semantic,
                size,
                allocation_class,
                descriptor: Arc::clone(&descriptor),
            };
            if cache.sequence.len() < MAX_CACHED_SEQUENCE_DESCRIPTORS {
                cache.sequence.push(entry);
            } else {
                let index = cache.next_sequence % MAX_CACHED_SEQUENCE_DESCRIPTORS;
                cache.sequence[index] = entry;
                cache.next_sequence = (index + 1) % MAX_CACHED_SEQUENCE_DESCRIPTORS;
            }
            Ok(descriptor)
        })
    }

    /// Reuses immutable shape-specialized layouts without a global cache.
    pub(super) fn specialized_descriptor(
        &mut self,
        semantic: SemanticTypeId,
        size: usize,
        alignment: usize,
        reference_offsets: &[usize],
        allocation_class: AllocationClass,
        representation: &[u8],
    ) -> Result<Arc<ManagedTypeDescriptor>, ManagedMemoryError> {
        OWNER_DESCRIPTOR_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if let Some(entry) = cache.specialized.iter().find(|entry| {
                entry.semantic == semantic
                    && entry.size == size
                    && entry.alignment == alignment
                    && entry.allocation_class == allocation_class
                    && entry.representation.as_ref() == representation
                    && entry.descriptor.reference_offsets() == reference_offsets
            }) {
                return Ok(Arc::clone(&entry.descriptor));
            }
            let descriptor = Arc::new(ManagedTypeDescriptor::new_specialized(
                semantic,
                size,
                alignment,
                reference_offsets.to_vec(),
                allocation_class,
                representation,
            )?);
            let entry = SpecializedDescriptorCacheEntry {
                semantic,
                size,
                alignment,
                allocation_class,
                representation: representation.into(),
                descriptor: Arc::clone(&descriptor),
            };
            if cache.specialized.len() < MAX_CACHED_SPECIALIZED_DESCRIPTORS {
                cache.specialized.push(entry);
            } else {
                let index = cache.next_specialized % MAX_CACHED_SPECIALIZED_DESCRIPTORS;
                cache.specialized[index] = entry;
                cache.next_specialized = (index + 1) % MAX_CACHED_SPECIALIZED_DESCRIPTORS;
            }
            Ok(descriptor)
        })
    }

    /// Reads one immutable object payload after validating owner and generation.
    pub fn read<T>(&self, reference: TvmRef<T>) -> Result<&[u8], ManagedMemoryError> {
        self.descriptor_and_payload(reference)
            .map(|(_, payload)| payload)
    }

    /// Returns the canonical descriptor attached to one live object.
    pub fn descriptor<T>(
        &self,
        reference: TvmRef<T>,
    ) -> Result<&ManagedTypeDescriptor, ManagedMemoryError> {
        self.descriptor_and_payload(reference)
            .map(|(descriptor, _)| descriptor)
    }

    /// Resolves one object once and borrows both its descriptor and payload.
    #[inline]
    pub(super) fn descriptor_and_payload<T>(
        &self,
        reference: TvmRef<T>,
    ) -> Result<(&ManagedTypeDescriptor, &[u8]), ManagedMemoryError> {
        self.resolve_object(reference.erase())
    }

    /// Share the lookup across pointee types. Erasure preserves the owner,
    /// generation and offset, which still require validation on every read.
    fn resolve_object(
        &self,
        reference: TvmRef<()>,
    ) -> Result<(&ManagedTypeDescriptor, &[u8]), ManagedMemoryError> {
        let offset = self.decode_reference_offset(reference.encoded().get())?;
        let metadata = self
            .objects
            .get(&offset)
            .ok_or(ManagedMemoryError::UnknownReference)?;
        let payload = self
            .space
            .get(offset..offset + metadata.descriptor.size())
            .ok_or(ManagedMemoryError::CorruptedRelocationMetadata)?;
        Ok((metadata.descriptor.as_ref(), payload))
    }

    /// Decodes and validates one actor-local reference received from native code.
    pub(crate) fn validate_abi_reference(
        &self,
        encoded: u64,
        semantic_id: super::SemanticTypeId,
    ) -> Result<TvmRef<()>, ManagedMemoryError> {
        let (reference, actual) = self.abi_reference_semantic_id(encoded)?;
        if actual != semantic_id {
            return Err(ManagedMemoryError::ManagedTypeMismatch);
        }
        Ok(reference)
    }

    /// Decodes one actor-local ABI reference and reports its semantic identity.
    pub(crate) fn abi_reference_semantic_id(
        &self,
        encoded: u64,
    ) -> Result<(TvmRef<()>, SemanticTypeId), ManagedMemoryError> {
        let encoded = usize::try_from(encoded)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(ManagedMemoryError::UnknownReference)?;
        let reference = TvmRef::from_encoded(encoded);
        let semantic_id = self.descriptor(reference)?.semantic_id();
        Ok((reference, semantic_id))
    }

    /// Reads and validates one managed-reference field from a live object.
    pub fn reference_field<T>(
        &self,
        object: TvmRef<T>,
        reference_offset: usize,
    ) -> Result<TvmRef<()>, ManagedMemoryError> {
        let object_offset = self.decode_reference_offset(object.erase().encoded().get())?;
        let metadata = self
            .objects
            .get(&object_offset)
            .ok_or(ManagedMemoryError::UnknownReference)?;
        if metadata
            .descriptor
            .reference_offsets()
            .binary_search(&reference_offset)
            .is_err()
        {
            return Err(ManagedMemoryError::InvalidReferenceMap);
        }
        let encoded = read_reference(&self.space, object_offset + reference_offset)?;
        self.resolve_encoded(encoded)?;
        NonZeroUsize::new(encoded)
            .map(TvmRef::from_encoded)
            .ok_or(ManagedMemoryError::UnknownReference)
    }

    /// Reads one field from an already authenticated aggregate payload.
    pub(super) fn validated_payload_reference(
        &self,
        payload: &[u8],
        reference_offset: usize,
    ) -> Result<(TvmRef<()>, SemanticTypeId), ManagedMemoryError> {
        let encoded = read_reference(payload, reference_offset)?;
        let encoded = NonZeroUsize::new(encoded).ok_or(ManagedMemoryError::UnknownReference)?;
        let reference = TvmRef::from_encoded(encoded);
        let semantic = self.descriptor(reference)?.semantic_id();
        Ok((reference, semantic))
    }

    /// Performs one bounded precise copying collection and relocates every root.
    pub fn collect(
        &mut self,
        roots: &mut [ManagedRoot],
        work_budget_bytes: usize,
    ) -> Result<CollectionStats, ManagedMemoryError> {
        let (mut forwarding, work_bytes) = self.trace_live_offsets(roots, work_budget_bytes)?;
        let bytes_before = self.space.len();
        let objects_before = self.objects.len();
        let new_token = next_token();
        let mut new_space = Vec::with_capacity(bytes_before.min(self.limits.hard_bytes));
        let mut new_external_sequences = ExternalSequences::default();
        // Ordered copying cannot move any object before the first hole.
        // Copy that entire run with its existing alignment padding.
        let prefix = forwarding
            .iter()
            .position(|&mark| mark == u32::MAX)
            .unwrap_or(forwarding.len());
        let (unchanged, remaining) = forwarding.split_at_mut(prefix);
        let (stable, moving) = self.objects.entries.split_at(prefix);
        if let Some((offset, metadata)) = stable.last() {
            let end = *offset + metadata.descriptor.size();
            let source = self
                .space
                .get(..end)
                .ok_or(ManagedMemoryError::CorruptedRelocationMetadata)?;
            new_space.extend_from_slice(source);
            for ((offset, _), destination) in stable.iter().zip(unchanged) {
                *destination = *offset as u32;
            }
            new_external_sequences.copy_prefix(&self.external_sequences, end);
        }
        let prefix_end = new_space.len();
        for ((old_offset, metadata), destination) in moving.iter().zip(remaining) {
            if *destination == u32::MAX {
                continue;
            }
            let new_offset = align_up(new_space.len(), metadata.descriptor.alignment())?;
            new_space.resize(new_offset, 0);
            let source = self
                .space
                .get(*old_offset..*old_offset + metadata.descriptor.size())
                .ok_or(ManagedMemoryError::CorruptedRelocationMetadata)?;
            new_space.extend_from_slice(source);
            *destination = new_offset as u32;
            if let Some(external) = self.external_sequences.get(old_offset) {
                new_external_sequences.insert(new_offset, external.clone());
            }
        }

        relocate_object_fields(
            &mut new_space,
            self.token,
            new_token,
            &self.objects,
            &forwarding,
            prefix_end,
        )?;
        for root in roots.iter_mut() {
            if root.owner() != self.owner {
                return Err(ManagedMemoryError::CrossActorReference);
            }
            let old_offset = self.resolve_offset(root.reference())?;
            let new_offset = support::forwarded_offset(&self.objects, &forwarding, old_offset)?;
            root.relocate(reference_with_token(new_token, new_offset)?);
        }

        self.retire_token(self.token);
        self.token = new_token;
        self.space = new_space;
        self.objects.compact(&forwarding, prefix);
        self.external_sequences = new_external_sequences;
        self.adapt_collection_threshold();
        self.collections = self.collections.saturating_add(1);
        Ok(CollectionStats {
            bytes_before,
            bytes_after: self.space.len(),
            objects_before,
            objects_after: self.objects.len(),
            work_bytes,
        })
    }

    /// Reclaims the complete actor heap immediately at actor exit.
    pub fn reclaim_all(&mut self) {
        self.space.clear();
        self.objects.clear();
        self.external_sequences.clear();
        self.reset_collection_threshold();
        self.reuse_underutilized_count = 0;
        self.retire_token(self.token);
        self.token = self.next_reuse_token();
    }

    /// Reclaims a completed actor heap for bounded shard-local reuse.
    pub(crate) fn reclaim_for_reuse(&mut self) {
        if self.space.capacity() > MAX_RETAINED_REUSE_BYTES
            && self.space.len() <= REUSE_UNDERUTILIZED_BYTES
        {
            self.reuse_underutilized_count = self.reuse_underutilized_count.saturating_add(1);
        } else {
            self.reuse_underutilized_count = 0;
        }
        let retired = self.token;
        self.space.clear();
        self.objects.clear();
        self.external_sequences.clear();
        self.reset_collection_threshold();
        if self.reuse_underutilized_count >= REUSE_UNDERUTILIZED_LIMIT {
            self.space
                .shrink_to(INITIAL_HEAP_BYTES.min(self.limits.soft_bytes));
            self.objects.shrink_for_reuse();
            self.reuse_underutilized_count = 0;
        }
        self.retired_tokens.clear();
        self.latest_retired_token = Some(retired);
        self.token = self.next_reuse_token();
        self.collections = 0;
    }

    /// Retains complete stale-token classification while keeping the newest
    /// generation in a direct slot.
    fn retire_token(&mut self, token: u32) {
        if let Some(previous) = self.latest_retired_token.replace(token) {
            self.retired_tokens.insert(previous);
        }
    }

    /// Assigns an already-reclaimed heap to one new actor owner.
    pub(crate) fn assign_recycled_owner(&mut self, owner: ActorId) {
        debug_assert!(self.space.is_empty());
        debug_assert!(self.objects.is_empty());
        self.owner = owner;
    }

    /// Returns the live marks and the exact charge, including external storage.
    fn trace_live_offsets(
        &self,
        roots: &[ManagedRoot],
        work_budget_bytes: usize,
    ) -> Result<(Vec<u32>, usize), ManagedMemoryError> {
        // A valid object starts below u32::MAX. Mark live entries on enqueue
        // so shared objects occupy one queue slot. Ordered copying replaces
        // the marks with destination offsets before any field is relocated.
        let mut forwarding = vec![u32::MAX; self.objects.len()];
        let mut queue = VecDeque::new();
        let mut enqueue = |encoded, queue: &mut VecDeque<usize>| {
            let offset = self.decode_reference_offset(encoded)?;
            let index = self
                .objects
                .index_of(offset)
                .ok_or(ManagedMemoryError::UnknownReference)?;
            if forwarding[index] == u32::MAX {
                forwarding[index] = 0;
                queue.push_back(index);
            }
            Ok::<_, ManagedMemoryError>(())
        };
        for root in roots {
            if root.owner() != self.owner {
                return Err(ManagedMemoryError::CrossActorReference);
            }
            enqueue(root.reference().encoded().get(), &mut queue)?;
        }
        let mut work = 0_usize;
        let mut live_end = 0;
        while let Some(index) = queue.pop_front() {
            live_end = live_end.max(index + 1);
            let (offset, metadata) = &self.objects.entries[index];
            let external_bytes = self.external_sequences.get(offset).map_or(0, Bytes::len);
            work = work
                .checked_add(metadata.descriptor.size() + external_bytes + METADATA_WORK_BYTES)
                .ok_or(ManagedMemoryError::CollectionBudgetExceeded)?;
            if work > work_budget_bytes {
                return Err(ManagedMemoryError::CollectionBudgetExceeded);
            }
            for reference_offset in metadata.descriptor.reference_offsets() {
                let encoded = read_reference(&self.space, offset + reference_offset)?;
                enqueue(encoded, &mut queue)
                    .map_err(|_| ManagedMemoryError::CorruptedRelocationMetadata)?;
            }
        }
        // No field or root can refer to an object above the last marked entry.
        forwarding.truncate(live_end);
        Ok((forwarding, work))
    }

    /// Resolves a typed reference into a validated active-space offset.
    fn resolve_offset<T>(&self, reference: TvmRef<T>) -> Result<usize, ManagedMemoryError> {
        self.resolve_encoded(reference.encoded().get())
    }

    /// Resolves an encoded reference while distinguishing foreign and stale tokens.
    fn resolve_encoded(&self, encoded: usize) -> Result<usize, ManagedMemoryError> {
        let offset = self.decode_reference_offset(encoded)?;
        if !self.objects.contains_key(&offset) {
            return Err(ManagedMemoryError::UnknownReference);
        }
        Ok(offset)
    }

    /// Validates actor/generation identity and decodes the object offset.
    fn decode_reference_offset(&self, encoded: usize) -> Result<usize, ManagedMemoryError> {
        let token = (encoded >> TOKEN_SHIFT) as u32;
        if token != self.token {
            return Err(self.inactive_token_error(token));
        }
        (encoded & OFFSET_MASK)
            .checked_sub(1)
            .ok_or(ManagedMemoryError::UnknownReference)
    }

    /// Only a token mismatch requires searching the retired generations.
    #[cold]
    fn inactive_token_error(&self, token: u32) -> ManagedMemoryError {
        if self.latest_retired_token == Some(token) || self.retired_tokens.contains(&token) {
            ManagedMemoryError::StaleReference
        } else {
            ManagedMemoryError::CrossActorReference
        }
    }

    /// Creates a typed reference to an existing active-space object.
    fn reference_for_offset<T>(&self, offset: usize) -> Result<TvmRef<T>, ManagedMemoryError> {
        reference_with_token(self.token, offset)
    }
}

#[cfg(test)]
#[path = "heap_test_support.rs"]
mod heap_test_support;

#[path = "heap/message_graph.rs"]
mod message_graph;
