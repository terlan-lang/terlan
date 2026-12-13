//! Shared blocks of terminal actions in LALRPOP's original state-major order.

use std::ops::Index;

pub(crate) const WIDTH: usize = 8;

pub(crate) struct ActionTable<'a, Id> {
    pub(crate) len: usize,
    pub(crate) ids: &'a [Id],
    pub(crate) blocks: &'a [[i32; WIDTH]],
}

impl<Id: Copy + Into<u32>> Index<usize> for ActionTable<'_, Id> {
    type Output = i32;

    #[inline]
    fn index(&self, index: usize) -> &i32 {
        assert!(index < self.len);
        let block = self.ids[index / WIDTH].into() as usize;
        &self.blocks[block][index % WIDTH]
    }
}
