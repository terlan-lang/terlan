//! Shared validation of compact, zero-field variants against the admitted image.

use super::super::{
    AtomIndex, ManagedAggregateDescriptor, ManagedLayoutRegistry, ManagedMemoryError,
    SemanticTypeId,
};

/// Managed references have a nonzero token in the upper half of their ABI word.
/// A compact word is only a candidate variant, not proof of a valid union value.
pub(crate) fn is_immediate_union_word(word: i64) -> bool {
    u64::from_ne_bytes(word.to_ne_bytes()) >> 32 == 0
}

/// Resolves a compact atom using its exact union identity and image-local table.
/// Payload-bearing, unknown and ambiguous variants must not become references.
pub(crate) fn immediate_variant(
    layouts: &ManagedLayoutRegistry,
    semantic: SemanticTypeId,
    word: i64,
) -> Result<&ManagedAggregateDescriptor, ManagedMemoryError> {
    let index = u32::try_from(word).map_err(|_| ManagedMemoryError::InvalidAggregateField)?;
    let identity = layouts.atom_identity(AtomIndex::from_runtime(index))?;
    let mut candidates = layouts.layouts(semantic).iter().filter(|layout| {
        layout.fields().is_empty()
            && layout
                .variant_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(identity))
    });
    let candidate = candidates
        .next()
        .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
    if candidates.any(|other| other.managed().fingerprint() != candidate.managed().fingerprint()) {
        return Err(ManagedMemoryError::ManagedTypeMismatch);
    }
    Ok(candidate)
}

/// Canonicalizes one admitted zero-field variant to its image-local atom word.
///
/// Generated code may reach the generic managed allocator for a nullary union
/// constructor. Returning an actor-owned allocation from that boundary makes
/// the same logical value unsafe to capture in another actor's continuation.
/// Payload-bearing aggregates and non-variant records remain heap allocated.
pub(crate) fn immediate_variant_word(
    layouts: &ManagedLayoutRegistry,
    descriptor: &ManagedAggregateDescriptor,
) -> Result<Option<u64>, ManagedMemoryError> {
    let Some(identity) = descriptor.variant_name() else {
        return Ok(None);
    };
    if !descriptor.fields().is_empty() {
        return Ok(None);
    }
    let admitted = layouts
        .layouts(descriptor.managed().semantic_id())
        .iter()
        .any(|candidate| candidate.managed().fingerprint() == descriptor.managed().fingerprint());
    if !admitted {
        return Err(ManagedMemoryError::ManagedTypeMismatch);
    }
    let Some(atom_identity) = layouts
        .atom_identities()
        .find(|candidate| candidate.eq_ignore_ascii_case(identity))
    else {
        return Ok(None);
    };
    Ok(Some(u64::from(layouts.atom_index(atom_identity)?.get())))
}
