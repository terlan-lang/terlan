//! Checked constant-index facts bound to one immutable fixed aggregate shape.

use crate::terlan_typeck::CoreExpr;

/// Proof that evaluating an index is total and selects a slot of this exact width.
pub(super) struct FixedIndex {
    position: usize,
    length: usize,
}

impl FixedIndex {
    /// Accepts only closed integer expressions whose checked evaluation succeeds.
    pub(super) fn prove(expression: &CoreExpr, length: usize) -> Option<Self> {
        let position = usize::try_from(crate::terlan_typeck::core_expr_lowering::constant_index(
            expression,
        )?)
        .ok()?;
        (position < length).then_some(Self { position, length })
    }

    pub(super) fn position(&self) -> usize {
        self.position
    }

    /// A proof for another shape cannot select an alias from this one.
    pub(super) fn select<'a, T>(&self, slots: &'a [T]) -> Option<&'a T> {
        (slots.len() == self.length).then(|| &slots[self.position])
    }
}

#[cfg(test)]
#[path = "index_test.rs"]
mod tests;
