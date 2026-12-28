//! Shared blocks of terminal actions in LALRPOP's original state-major order.

use std::ops::Index;

pub(crate) const WIDTH: usize = 8;

pub(crate) struct ActionTable<'a, Id, Action> {
    pub(crate) len: usize,
    pub(crate) ids: &'a [Id],
    pub(crate) blocks: &'a [[Action; WIDTH]],
}

impl<Id: Copy + Into<u32>, Action> Index<usize> for ActionTable<'_, Id, Action> {
    type Output = Action;

    #[inline]
    fn index(&self, index: usize) -> &Action {
        assert!(index < self.len);
        let block = self.ids[index / WIDTH].into() as usize;
        &self.blocks[block][index % WIDTH]
    }
}
