//! Validate construction inputs and preserve insertion order before allocation.

use super::*;
use std::collections::HashMap;

/// Deduplicate using the same hashes as the indexed root. Scanning every
/// existing key would exhaust the public conversion budget before promoting
/// a map with a few hundred distinct aggregate keys.
pub(super) fn from_entries<S: ManagedKeySemantics>(
    heap: &mut ActorHeap,
    descriptor: &ManagedMapDescriptor,
    entries: &[(ManagedFieldValue, ManagedFieldValue)],
    semantics: &mut S,
) -> Result<TvmRef<ManagedMap>, ManagedMemoryError> {
    let mut unique: SmallVec<[(ManagedFieldValue, ManagedFieldValue); INLINE_MAP_ENTRIES]> =
        SmallVec::with_capacity(entries.len());
    let mut hashes = Vec::new();
    let mut buckets = HashMap::<u64, SmallVec<[usize; 1]>>::new();
    let indexed = should_use_indexed_map(entries.len());
    for &(key, value) in entries {
        validate_typed_value(heap, descriptor.key_type, key)?;
        validate_typed_value(heap, descriptor.value_type, value)?;
        let existing = if indexed {
            let hash = semantics.hash(heap, key)?;
            let bucket = buckets.entry(hash).or_default();
            let mut found = None;
            for &slot in bucket.iter() {
                if semantics.equivalent(heap, unique[slot].0, key)? {
                    found = Some(slot);
                    break;
                }
            }
            if found.is_none() {
                bucket.push(unique.len());
                hashes.push(hash);
            }
            found
        } else {
            find_key(heap, &unique, key, semantics)?
        };
        if let Some(index) = existing {
            unique[index].1 = value;
        } else {
            unique.push((key, value));
        }
    }
    if should_use_indexed_map(unique.len()) {
        allocate_indexed_map(heap, descriptor, &unique, hashes)
    } else {
        allocate_flat_map(heap, descriptor, &unique)
    }
}

/// Selects and allocates the canonical root profile for one entry sequence.
pub(super) fn allocate_map<S: ManagedKeySemantics>(
    heap: &mut ActorHeap,
    descriptor: &ManagedMapDescriptor,
    entries: &[(ManagedFieldValue, ManagedFieldValue)],
    semantics: &mut S,
) -> Result<TvmRef<ManagedMap>, ManagedMemoryError> {
    if !should_use_indexed_map(entries.len()) {
        return allocate_flat_map(heap, descriptor, entries);
    }
    let hashes = entries
        .iter()
        .map(|(key, _)| semantics.hash(heap, *key))
        .collect::<Result<Vec<_>, _>>()?;
    allocate_indexed_map(heap, descriptor, entries, hashes)
}

/// Allocate a checked root using the hashes from the same semantic domain.
fn allocate_indexed_map(
    heap: &mut ActorHeap,
    descriptor: &ManagedMapDescriptor,
    entries: &[(ManagedFieldValue, ManagedFieldValue)],
    hashes: Vec<u64>,
) -> Result<TvmRef<ManagedMap>, ManagedMemoryError> {
    debug_assert_eq!(entries.len(), hashes.len());
    let mut indexed = Vec::with_capacity(entries.len());
    let mut order_values = Vec::with_capacity(entries.len());
    for (&(key, value), hash) in entries.iter().zip(hashes) {
        let entry = allocate_entry(heap, descriptor, key, value)?;
        indexed.push(achamp::IndexedEntry { hash, entry });
        order_values.push(ManagedFieldValue::Reference(entry.erase()));
    }
    let trie = achamp::build(heap, descriptor, &indexed, 0)?;
    let order = heap.list_from_elements(&descriptor.order, &order_values)?;
    allocate_indexed_root(heap, descriptor, entries.len(), trie, order)
}
