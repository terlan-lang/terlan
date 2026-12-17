//! A layout can be visible to hundreds of modules. Preserve each module's
//! exact layout order and share its immutable descriptor bytes after loading.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::compiler::native_ir::{NativeContinuation, NativeFunction, NativeModule};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredModules<'a> {
    layouts: Vec<Arc<[u8]>>,
    modules: Vec<Module<'a>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Module<'a> {
    name: Cow<'a, str>,
    functions: Cow<'a, [NativeFunction]>,
    continuations: Cow<'a, [NativeContinuation]>,
    layouts: Vec<u32>,
    collections: Vec<u32>,
    atoms: Cow<'a, [String]>,
}

impl<'a> StoredModules<'a> {
    pub(super) fn capture(modules: &'a [NativeModule]) -> Option<Self> {
        let mut layouts = Vec::new();
        let mut indices = HashMap::new();
        let mut intern = |bytes: &'a Arc<[u8]>| {
            if let Some(&index) = indices.get(bytes.as_ref()) {
                return Some(index);
            }
            let index = u32::try_from(layouts.len()).ok()?;
            indices.insert(bytes.as_ref(), index);
            layouts.push(Arc::clone(bytes));
            Some(index)
        };
        let mut stored = Vec::with_capacity(modules.len());
        for module in modules {
            stored.push(Module {
                name: Cow::Borrowed(&module.name),
                functions: Cow::Borrowed(&module.functions),
                continuations: Cow::Borrowed(&module.continuations),
                layouts: module
                    .managed_layouts
                    .iter()
                    .map(&mut intern)
                    .collect::<Option<_>>()?,
                collections: module
                    .managed_collections
                    .iter()
                    .map(&mut intern)
                    .collect::<Option<_>>()?,
                atoms: Cow::Borrowed(&module.atoms),
            });
        }
        Some(Self {
            layouts,
            modules: stored,
        })
    }

    pub(super) fn restore(self) -> Option<Vec<NativeModule>> {
        let resolve = |index: u32| self.layouts.get(index as usize).cloned();
        self.modules
            .into_iter()
            .map(|module| {
                Some(NativeModule {
                    name: module.name.into_owned(),
                    functions: module.functions.into_owned(),
                    continuations: module.continuations.into_owned(),
                    managed_layouts: module
                        .layouts
                        .into_iter()
                        .map(resolve)
                        .collect::<Option<_>>()?,
                    managed_collections: module
                        .collections
                        .into_iter()
                        .map(resolve)
                        .collect::<Option<_>>()?,
                    atoms: module.atoms.into_owned(),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_references_preserve_order_share_bytes_and_reject_missing_entries() {
        let module = |name: &str| NativeModule {
            name: name.into(),
            functions: vec![],
            continuations: vec![],
            managed_layouts: vec![Arc::from([3, 4]), Arc::from([1, 2])],
            managed_collections: vec![Arc::from([5, 6])],
            atoms: vec!["ok".into()],
        };
        let modules = vec![module("a"), module("b")];
        let stored = StoredModules::capture(&modules).unwrap();
        assert_eq!(stored.layouts.len(), 3);
        let loaded = stored.restore().unwrap();
        assert_eq!(loaded, modules);
        assert!(Arc::ptr_eq(
            &loaded[0].managed_layouts[1],
            &loaded[1].managed_layouts[1]
        ));
        let mut invalid = StoredModules::capture(&modules).unwrap();
        invalid.modules[0].collections[0] = u32::MAX;
        assert!(invalid.restore().is_none());
    }
}
