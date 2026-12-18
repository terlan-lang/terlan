//! Direct and transitive accounting for actor-owned managed values.

use std::collections::{BTreeSet, VecDeque};

use bytes::Bytes;

use super::super::{ActorHeap, ManagedMemoryError, TvmRef};
use super::read_reference;

impl ActorHeap {
    /// Read opaque handle identities from the compacted heap. The collector
    /// already traced nested aggregates, closures, lists and mailbox roots.
    pub(crate) fn live_resource_ids(
        &self,
        layouts: &super::super::ManagedLayoutRegistry,
    ) -> Result<BTreeSet<u64>, String> {
        use super::super::ManagedFieldValue;
        let mut ids = BTreeSet::new();
        for (offset, object) in &self.objects.entries {
            let descriptor = &object.descriptor;
            let Some(layout) = layouts
                .layouts(descriptor.semantic_id())
                .iter()
                .find(|layout| {
                    layout.managed().fingerprint() == descriptor.fingerprint()
                        && layout
                            .fields()
                            .iter()
                            .any(|field| field.name() == Some("$native_id"))
                })
            else {
                continue;
            };
            let reference = self
                .reference_for_offset(*offset)
                .map_err(|e| e.to_string())?;
            let value = self
                .read_aggregate(reference, layout)
                .map_err(|e| e.to_string())?;
            for (index, field) in layout.fields().iter().enumerate() {
                if field.name() == Some("$native_id") {
                    let ManagedFieldValue::Int(id) =
                        value.field(index).map_err(|e| e.to_string())?
                    else {
                        return Err("invalid native resource identity".into());
                    };
                    ids.insert(id as u64);
                }
            }
        }
        Ok(ids)
    }

    /// Returns bytes owned directly by one live managed object.
    ///
    /// The result includes the object's fixed payload and any immutable
    /// out-of-line bytes owned by that object. Referenced child objects are not
    /// included.
    pub fn shallow_size<T>(&self, reference: TvmRef<T>) -> Result<usize, ManagedMemoryError> {
        let offset = self.resolve_offset(reference)?;
        let metadata = self
            .objects
            .get(&offset)
            .ok_or(ManagedMemoryError::UnknownReference)?;
        metadata
            .descriptor
            .size()
            .checked_add(self.external_sequences.get(&offset).map_or(0, Bytes::len))
            .ok_or(ManagedMemoryError::AllocationLimitExceeded)
    }

    /// Returns the distinct transitive bytes retained by one live managed object.
    ///
    /// Shared descendants are counted once, and traversal terminates for cyclic
    /// object graphs. Runtime object-table bookkeeping and spare heap capacity
    /// are deliberately excluded.
    pub fn retained_size<T>(&self, reference: TvmRef<T>) -> Result<usize, ManagedMemoryError> {
        let mut pending = VecDeque::from([self.resolve_offset(reference)?]);
        let mut visited = BTreeSet::new();
        let mut retained = 0_usize;
        while let Some(offset) = pending.pop_front() {
            if !visited.insert(offset) {
                continue;
            }
            let metadata = self
                .objects
                .get(&offset)
                .ok_or(ManagedMemoryError::UnknownReference)?;
            retained = retained
                .checked_add(metadata.descriptor.size())
                .and_then(|bytes| {
                    bytes.checked_add(self.external_sequences.get(&offset).map_or(0, Bytes::len))
                })
                .ok_or(ManagedMemoryError::AllocationLimitExceeded)?;
            for reference_offset in metadata.descriptor.reference_offsets() {
                let encoded = read_reference(&self.space, offset + reference_offset)?;
                pending.push_back(
                    self.resolve_encoded(encoded)
                        .map_err(|_| ManagedMemoryError::CorruptedRelocationMetadata)?,
                );
            }
        }
        Ok(retained)
    }
}
