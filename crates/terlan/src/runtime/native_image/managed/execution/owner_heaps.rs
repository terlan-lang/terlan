//! Owner-local heap lookup optimized for the fixed service actor.

use std::collections::HashMap;

use super::ActorHeap;

/// Actor heaps with direct nullable slots for the common scheduler/worker pair.
///
/// Additional live actors retain keyed lookup without forcing the persistent
/// service actor through hashing on every managed allocation and response
/// materialization.
#[derive(Debug, Default)]
pub(super) struct ManagedOwnerHeaps {
    primary: Option<(u64, ActorHeap)>,
    secondary: Option<(u64, ActorHeap)>,
    overflow: HashMap<u64, ActorHeap>,
}

impl ManagedOwnerHeaps {
    pub(super) fn contains_key(&self, owner: &u64) -> bool {
        self.primary
            .as_ref()
            .is_some_and(|(primary, _)| primary == owner)
            || self
                .secondary
                .as_ref()
                .is_some_and(|(secondary, _)| secondary == owner)
            || self.overflow.contains_key(owner)
    }

    pub(super) fn get(&self, owner: &u64) -> Option<&ActorHeap> {
        match self.primary.as_ref() {
            Some((primary, heap)) if primary == owner => Some(heap),
            _ => match self.secondary.as_ref() {
                Some((secondary, heap)) if secondary == owner => Some(heap),
                _ => self.overflow.get(owner),
            },
        }
    }

    pub(super) fn get_mut(&mut self, owner: &u64) -> Option<&mut ActorHeap> {
        match self.primary.as_mut() {
            Some((primary, heap)) if primary == owner => Some(heap),
            _ => match self.secondary.as_mut() {
                Some((secondary, heap)) if secondary == owner => Some(heap),
                _ => self.overflow.get_mut(owner),
            },
        }
    }

    pub(super) fn insert(&mut self, owner: u64, heap: ActorHeap) -> Option<ActorHeap> {
        match self.primary.as_mut() {
            Some((primary, existing)) if *primary == owner => {
                Some(std::mem::replace(existing, heap))
            }
            None => {
                self.primary = Some((owner, heap));
                None
            }
            Some(_) => match self.secondary.as_mut() {
                Some((secondary, existing)) if *secondary == owner => {
                    Some(std::mem::replace(existing, heap))
                }
                None => {
                    self.secondary = Some((owner, heap));
                    None
                }
                Some(_) => self.overflow.insert(owner, heap),
            },
        }
    }

    /// Returns one owner heap, creating it only when no direct or keyed slot exists.
    pub(super) fn get_or_try_insert_with<E>(
        &mut self,
        owner: u64,
        create: impl FnOnce() -> Result<ActorHeap, E>,
    ) -> Result<&mut ActorHeap, E> {
        if self
            .primary
            .as_ref()
            .is_some_and(|(primary, _)| *primary == owner)
        {
            return Ok(&mut self.primary.as_mut().expect("checked primary").1);
        }
        if self
            .secondary
            .as_ref()
            .is_some_and(|(secondary, _)| *secondary == owner)
        {
            return Ok(&mut self.secondary.as_mut().expect("checked secondary").1);
        }
        if self.primary.is_none() {
            let heap = match self.overflow.remove(&owner) {
                Some(heap) => heap,
                None => create()?,
            };
            self.primary = Some((owner, heap));
            return Ok(&mut self.primary.as_mut().expect("inserted primary").1);
        }
        if self.secondary.is_none() {
            let heap = match self.overflow.remove(&owner) {
                Some(heap) => heap,
                None => create()?,
            };
            self.secondary = Some((owner, heap));
            return Ok(&mut self.secondary.as_mut().expect("inserted secondary").1);
        }
        use std::collections::hash_map::Entry;
        match self.overflow.entry(owner) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => Ok(entry.insert(create()?)),
        }
    }

    pub(super) fn remove(&mut self, owner: &u64) -> Option<ActorHeap> {
        if self
            .primary
            .as_ref()
            .is_some_and(|(primary, _)| primary == owner)
        {
            return self.primary.take().map(|(_, heap)| heap);
        }
        if self
            .secondary
            .as_ref()
            .is_some_and(|(secondary, _)| secondary == owner)
        {
            return self.secondary.take().map(|(_, heap)| heap);
        }
        self.overflow.remove(owner)
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &ActorHeap> {
        self.primary
            .iter()
            .map(|(_, heap)| heap)
            .chain(self.secondary.iter().map(|(_, heap)| heap))
            .chain(self.overflow.values())
    }

    pub(super) fn len(&self) -> usize {
        usize::from(self.primary.is_some())
            + usize::from(self.secondary.is_some())
            + self.overflow.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::native_image::managed::{ActorId, HeapLimits};

    fn heap(owner: u64) -> ActorHeap {
        ActorHeap::new(
            ActorId::new(owner).expect("actor"),
            HeapLimits::new(1024, 4096).expect("limits"),
        )
        .expect("heap")
    }

    #[test]
    fn two_common_owners_avoid_the_overflow_map() {
        let mut heaps = ManagedOwnerHeaps::default();
        assert!(heaps.insert(11, heap(11)).is_none());
        assert!(heaps.insert(12, heap(12)).is_none());
        assert!(heaps.overflow.is_empty());
        assert_eq!(heaps.len(), 2);
        assert!(heaps.contains_key(&11));
        assert!(heaps.contains_key(&12));
        assert_eq!(heaps.get(&11).map(|heap| heap.owner().get()), Some(11));
        assert_eq!(heaps.get(&12).map(|heap| heap.owner().get()), Some(12));
        assert_eq!(heaps.values().count(), 2);
    }

    #[test]
    fn replacement_removal_and_overflow_preserve_owner_identity() {
        let mut heaps = ManagedOwnerHeaps::default();
        heaps.insert(21, heap(21));
        heaps.insert(22, heap(22));
        heaps.insert(23, heap(23));
        assert_eq!(heaps.overflow.len(), 1);
        assert_eq!(heaps.len(), 3);
        assert_eq!(
            heaps.insert(22, heap(22)).map(|heap| heap.owner().get()),
            Some(22)
        );
        assert_eq!(heaps.get_mut(&23).map(|heap| heap.owner().get()), Some(23));
        assert_eq!(heaps.remove(&21).map(|heap| heap.owner().get()), Some(21));
        assert_eq!(heaps.remove(&22).map(|heap| heap.owner().get()), Some(22));
        assert_eq!(heaps.remove(&23).map(|heap| heap.owner().get()), Some(23));
        assert!(!heaps.contains_key(&21));
        assert!(!heaps.contains_key(&22));
        assert!(!heaps.contains_key(&23));
        assert_eq!(heaps.len(), 0);
    }

    #[test]
    fn get_or_insert_creates_each_owner_once() {
        let mut heaps = ManagedOwnerHeaps::default();
        let mut creations = 0;
        for owner in [31, 32, 33, 31, 32, 33] {
            let selected = heaps
                .get_or_try_insert_with(owner, || {
                    creations += 1;
                    Ok::<_, ()>(heap(owner))
                })
                .expect("heap");
            assert_eq!(selected.owner().get(), owner);
        }
        assert_eq!(creations, 3);
        assert_eq!(heaps.len(), 3);

        heaps.remove(&31);
        let selected = heaps
            .get_or_try_insert_with(33, || {
                creations += 1;
                Ok::<_, ()>(heap(33))
            })
            .expect("promoted heap");
        assert_eq!(selected.owner().get(), 33);
        assert_eq!(creations, 3);
        assert!(heaps.overflow.is_empty());
    }
}
