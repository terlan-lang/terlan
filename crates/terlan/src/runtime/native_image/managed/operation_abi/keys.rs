//! Schema-directed keys shared by public collection import and native operations.
//!
//! A key can move during collection or be rebuilt on entry to the VM. Its
//! address is never part of its hash. Equality still resolves hash collisions
//! through the same structural comparison used by Terlan expressions.

use super::super::{
    managed_binary_semantic_id, managed_bytes_semantic_id, managed_string_semantic_id, ActorHeap,
    ManagedCollectionKind, ManagedFieldType, ManagedFieldValue, ManagedKeySemantics,
    ManagedLayoutRegistry, ManagedMemoryError, ManagedScalarKeySemantics,
    ManagedStringKeySemantics, SemanticTypeId, TvmRef,
};
use super::equality::{aggregate_layout, managed_field_values_equal, require_semantic};

pub(crate) struct ManagedValueKeys<'a> {
    layouts: &'a ManagedLayoutRegistry,
    field: ManagedFieldType,
    budget: Option<&'a mut usize>,
}

impl<'a> ManagedValueKeys<'a> {
    pub(crate) fn new(layouts: &'a ManagedLayoutRegistry, field: ManagedFieldType) -> Self {
        Self {
            layouts,
            field,
            budget: None,
        }
    }

    /// Keep key work inside the caller's public conversion budget.
    pub(crate) fn with_budget(mut self, remaining: &'a mut usize) -> Self {
        self.budget = Some(remaining);
        self
    }

    fn charge(&mut self) -> Result<(), ManagedMemoryError> {
        if let Some(budget) = self.budget.as_deref_mut() {
            *budget = budget
                .checked_sub(1)
                .ok_or(ManagedMemoryError::CollectionBudgetExceeded)?;
        }
        Ok(())
    }

    fn field_hash(
        &mut self,
        heap: &ActorHeap,
        ty: ManagedFieldType,
        value: ManagedFieldValue,
        depth: usize,
    ) -> Result<u64, ManagedMemoryError> {
        if depth > 256 {
            return Err(ManagedMemoryError::CollectionBudgetExceeded);
        }
        self.charge()?;
        match (ty, value) {
            (ManagedFieldType::Reference(semantic), ManagedFieldValue::Reference(reference)) => {
                self.reference_hash(heap, semantic, reference, depth)
            }
            (ManagedFieldType::Reference(_), _) | (_, ManagedFieldValue::Reference(_)) => {
                Err(ManagedMemoryError::InvalidAggregateField)
            }
            _ => ManagedScalarKeySemantics.hash(heap, value),
        }
    }

    fn reference_hash(
        &mut self,
        heap: &ActorHeap,
        semantic: SemanticTypeId,
        reference: TvmRef<()>,
        depth: usize,
    ) -> Result<u64, ManagedMemoryError> {
        require_semantic(heap, semantic, reference)?;
        if semantic == managed_string_semantic_id() {
            return ManagedStringKeySemantics.hash(heap, ManagedFieldValue::Reference(reference));
        }
        if semantic == managed_bytes_semantic_id() {
            return Ok(hash_bytes(heap.read_bytes(reference.cast())?));
        }
        if semantic == managed_binary_semantic_id() {
            let view = heap.read_binary(reference.cast())?;
            let mut hash = view.bit_length() as u64;
            for i in 0..view.bit_length() {
                hash = mix(
                    hash,
                    u64::from(
                        view.bit(i)
                            .ok_or(ManagedMemoryError::InvalidSequenceLength)?,
                    ),
                );
            }
            return Ok(hash);
        }
        self.charge()?;
        let layouts = self.layouts;
        if let Some(collection) = layouts.collection(semantic) {
            return match collection.kind() {
                ManagedCollectionKind::List => {
                    let list = collection
                        .list_descriptor()
                        .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
                    let items = heap.list_elements(list, reference.cast())?;
                    let mut hash = items.len() as u64;
                    for item in items {
                        hash = mix(
                            hash,
                            self.field_hash(heap, list.element_type(), item, depth + 1)?,
                        );
                    }
                    Ok(hash)
                }
                // Set and map equality ignore insertion order. Combine complete
                // element hashes commutatively, keeping map key/value pairs intact.
                ManagedCollectionKind::Set => {
                    let set = collection
                        .set_descriptor()
                        .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
                    let items = heap.set_elements(set, reference.cast())?;
                    let mut hash = items.len() as u64;
                    for item in items {
                        hash = hash.wrapping_add(self.field_hash(
                            heap,
                            set.element_type(),
                            item,
                            depth + 1,
                        )?);
                    }
                    Ok(hash)
                }
                ManagedCollectionKind::Map => {
                    let map = collection
                        .map_descriptor()
                        .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
                    let entries = heap.map_entries(map, reference.cast())?;
                    let mut hash = entries.len() as u64;
                    for (key, value) in entries {
                        let key = self.field_hash(heap, map.key_type(), key, depth + 1)?;
                        let value = self.field_hash(heap, map.value_type(), value, depth + 1)?;
                        hash = hash.wrapping_add(mix(key, value));
                    }
                    Ok(hash)
                }
            };
        }
        let layout = aggregate_layout(heap, layouts, semantic, reference)?;
        let view = heap.read_aggregate(reference.cast(), &layout)?;
        let mut hash = hash_bytes(&layout.managed().fingerprint().bytes());
        for (index, field) in layout.fields().iter().enumerate() {
            hash = mix(
                hash,
                self.field_hash(heap, field.field_type(), view.field(index)?, depth + 1)?,
            );
        }
        Ok(hash)
    }
}

impl ManagedKeySemantics for ManagedValueKeys<'_> {
    fn equivalent(
        &mut self,
        heap: &ActorHeap,
        left: ManagedFieldValue,
        right: ManagedFieldValue,
    ) -> Result<bool, ManagedMemoryError> {
        // Public import used to materialize both keys before comparing them.
        // Charge their full traversal without allocating public value trees.
        if self.budget.is_some() && self.hash(heap, left)? != self.hash(heap, right)? {
            return Ok(false);
        }
        managed_field_values_equal(heap, self.layouts, self.field, left, right)
    }

    fn hash(
        &mut self,
        heap: &ActorHeap,
        value: ManagedFieldValue,
    ) -> Result<u64, ManagedMemoryError> {
        match self.field {
            ManagedFieldType::Reference(_) | ManagedFieldType::Atom => {
                self.field_hash(heap, self.field, value, 0)
            }
            _ => ManagedScalarKeySemantics.hash(heap, value),
        }
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        mix(hash, u64::from(*byte))
    })
}

fn mix(hash: u64, part: u64) -> u64 {
    (hash ^ part).wrapping_mul(0x100_0000_01b3)
}
