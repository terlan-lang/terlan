//! Qualified constructor metadata is frozen once per application pass.
//! Module-local aliases and anonymous records stay with their owner.

use super::{Arc, HashMap, HashSet, NativeConstructorLayout, NativeType};
use crate::terlan_typeck::CoreType;

type Identity = (String, usize);
type Layout = Arc<NativeConstructorLayout>;
pub(in crate::compiler::native_ir) type LayoutMap = HashMap<Identity, Layout>;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Table {
    entries: LayoutMap,
    variants: HashSet<(NativeType, u32)>,
}

fn variant(layout: &Layout) -> Option<(NativeType, u32)> {
    Some((layout.result, layout.descriptor.discriminant()?))
}

/// The two maps have disjoint domains. A real replacement of a shared
/// identity materializes a private table so scans and lookups always agree.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(in crate::compiler::native_ir) struct NativeConstructorLayouts {
    shared: Option<Arc<Table>>,
    local: Table,
    pub(super) recursive_unions: Arc<HashMap<String, CoreType>>,
}

impl NativeConstructorLayouts {
    pub(in crate::compiler::native_ir) fn new() -> Self {
        Self::default()
    }

    pub(super) fn freeze(self) -> Self {
        debug_assert!(self.shared.is_none());
        Self {
            shared: Some(Arc::new(self.local)),
            local: Table::default(),
            recursive_unions: self.recursive_unions,
        }
    }

    /// Resolve exactly one recursive field, only as the value or pattern descends.
    pub(in crate::compiler::native_ir) fn payload_type<'a>(
        &'a self,
        ty: &'a CoreType,
    ) -> &'a CoreType {
        match ty {
            CoreType::Named(name) => self.recursive_unions.get(name).unwrap_or(ty),
            _ => ty,
        }
    }

    pub(in crate::compiler::native_ir) fn shared(&self) -> Option<&LayoutMap> {
        self.shared.as_ref().map(|table| &table.entries)
    }

    pub(in crate::compiler::native_ir) fn local(&self) -> &LayoutMap {
        &self.local.entries
    }

    pub(in crate::compiler::native_ir) fn get(&self, key: &Identity) -> Option<&Layout> {
        self.local().get(key).or_else(|| self.shared()?.get(key))
    }

    pub(in crate::compiler::native_ir) fn contains_key(&self, key: &Identity) -> bool {
        self.get(key).is_some()
    }

    pub(super) fn has_variant(&self, result: NativeType, discriminant: u32) -> bool {
        let key = (result, discriminant);
        self.local.variants.contains(&key)
            || self
                .shared
                .as_ref()
                .is_some_and(|table| table.variants.contains(&key))
    }

    pub(in crate::compiler::native_ir) fn iter(
        &self,
    ) -> impl Iterator<Item = (&Identity, &Layout)> {
        self.local()
            .iter()
            .chain(self.shared().into_iter().flatten())
    }

    pub(in crate::compiler::native_ir) fn values(&self) -> impl Iterator<Item = &Layout> {
        self.iter().map(|(_, value)| value)
    }

    pub(super) fn insert_if_absent(&mut self, key: Identity, build: impl FnOnce() -> Layout) {
        if !self.contains_key(&key) {
            self.insert(key, build());
        }
    }

    pub(in crate::compiler::native_ir) fn insert(
        &mut self,
        key: Identity,
        layout: Layout,
    ) -> Option<Layout> {
        if self.shared().is_some_and(|base| base.contains_key(&key)) {
            let base = self.shared.take().expect("checked shared identity");
            self.local.entries.extend(base.entries.clone());
            self.local.variants.extend(&base.variants);
        }
        let new = variant(&layout);
        self.local.variants.extend(new);
        let old = self.local.entries.insert(key, layout);
        if let Some(previous) = old.as_ref().and_then(variant) {
            // Another alias may still identify the previous variant.
            if Some(previous) != new
                && !self
                    .local
                    .entries
                    .values()
                    .any(|value| variant(value) == Some(previous))
            {
                self.local.variants.remove(&previous);
            }
        }
        old
    }

    #[cfg(test)]
    pub(in crate::compiler::native_ir) fn len(&self) -> usize {
        self.local().len() + self.shared().map_or(0, LayoutMap::len)
    }

    #[cfg(test)]
    pub(in crate::compiler::native_ir) fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl std::ops::Index<&Identity> for NativeConstructorLayouts {
    type Output = Layout;
    fn index(&self, key: &Identity) -> &Layout {
        self.get(key).expect("unknown constructor identity")
    }
}
