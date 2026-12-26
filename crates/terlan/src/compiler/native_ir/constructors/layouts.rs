//! Qualified constructor metadata is frozen once per application pass.
//! Module-local aliases and anonymous records stay with their owner.

use super::{Arc, HashMap, HashSet, NativeConstructorLayout, NativeType};
use crate::terlan_typeck::CoreType;
use std::sync::OnceLock;

type Identity = (String, usize);
type Layout = Arc<NativeConstructorLayout>;
pub(in crate::compiler::native_ir) type LayoutMap = HashMap<Identity, Layout>;

type ResultEntry = (Box<str>, Layout);
type ResultIndex = HashMap<NativeType, ResultLayouts>;
type Projection = Result<(Arc<[u8]>, NativeType), String>;

#[derive(Debug, Default)]
struct ResultLayouts {
    entries: Vec<ResultEntry>,
    fields: OnceLock<HashMap<Box<str>, OnceLock<Projection>>>,
}
type NameIndex = HashMap<Box<str>, Vec<NamedLayout>>;
type CanonicalIndex = HashMap<Box<str>, Layout>;
type ControlIndex = HashMap<ControlShape, Vec<Layout>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::compiler::native_ir) enum ControlShape {
    Union(usize),
    Option,
}

#[derive(Debug)]
struct NamedLayout {
    arity: usize,
    exact: bool,
    layout: Layout,
}

#[derive(Clone, Debug, Default)]
struct Table {
    entries: LayoutMap,
    variants: HashSet<(NativeType, u32)>,
    by_result: OnceLock<Arc<ResultIndex>>,
    by_name: OnceLock<Arc<NameIndex>>,
    by_canonical: OnceLock<Arc<CanonicalIndex>>,
    by_control: OnceLock<Arc<ControlIndex>>,
}

// Lookup history does not participate in the identity of a layout table.
impl PartialEq for Table {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries && self.variants == other.variants
    }
}

impl Eq for Table {}

impl Table {
    fn named(&self, name: &str) -> &[NamedLayout] {
        if self.entries.is_empty() {
            return &[];
        }
        let index = self.by_name.get_or_init(|| {
            let mut index = NameIndex::new();
            for ((identity, arity), layout) in &self.entries {
                let mut add = |key: &str, exact| {
                    index.entry(key.into()).or_default().push(NamedLayout {
                        arity: *arity,
                        exact,
                        layout: Arc::clone(layout),
                    });
                };
                add(identity, true);
                if let Some((_, short)) = identity.rsplit_once('.') {
                    add(short, false);
                }
            }
            Arc::new(index)
        });
        index.get(name).map_or(&[], Vec::as_slice)
    }

    fn canonical(&self, contract: &str) -> Option<&Layout> {
        if self.entries.is_empty() {
            return None;
        }
        self.by_canonical
            .get_or_init(|| {
                let mut index = CanonicalIndex::new();
                for layout in self.entries.values() {
                    index
                        .entry(layout.descriptor.canonical_type().into())
                        .or_insert_with(|| Arc::clone(layout));
                }
                Arc::new(index)
            })
            .get(contract)
    }

    // A join can restore labels only from an equally sized union.
    // An exact Some tuple instead needs the declared Option signatures.
    fn control_results(&self, shape: ControlShape) -> &[Layout] {
        use crate::compiler::native_ir::structured_case::option_element_type;
        if self.entries.is_empty() {
            return &[];
        }
        self.by_control
            .get_or_init(|| {
                let mut index = ControlIndex::new();
                let mut seen = HashSet::new();
                for layout in self.entries.values() {
                    let Some(ty) = layout.result_core_type.as_ref() else {
                        continue;
                    };
                    let option = option_element_type(Some(ty)).is_some();
                    if !option && !matches!(ty, CoreType::Union(_)) {
                        continue;
                    }
                    // All constructors and aliases of one checked signature
                    // supply identical evidence. Different labels remain distinct.
                    if !seen.insert(ty) {
                        continue;
                    }
                    if let CoreType::Union(arms) = ty {
                        index
                            .entry(ControlShape::Union(arms.len()))
                            .or_default()
                            .push(Arc::clone(layout));
                    }
                    if option {
                        index
                            .entry(ControlShape::Option)
                            .or_default()
                            .push(Arc::clone(layout));
                    }
                }
                Arc::new(index)
            })
            .get(&shape)
            .map_or(&[], Vec::as_slice)
    }

    fn group(&self, result: NativeType) -> Option<&ResultLayouts> {
        if self.entries.is_empty() {
            return None;
        }
        // Retain every alias, in the same order as an exhaustive scan. Distinct
        // checked origins may share a physical representation.
        let index = self.by_result.get_or_init(|| {
            let mut index = ResultIndex::new();
            for ((name, _), layout) in &self.entries {
                index
                    .entry(layout.result)
                    .or_default()
                    .entries
                    .push((name.as_str().into(), Arc::clone(layout)));
            }
            Arc::new(index)
        });
        index.get(&result)
    }

    fn matching(&self, result: NativeType) -> &[ResultEntry] {
        self.group(result)
            .map_or(&[], |group| group.entries.as_slice())
    }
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

    fn named(&self, name: &str) -> impl Iterator<Item = &NamedLayout> {
        let shared = self
            .shared
            .as_ref()
            .map_or(&[][..], |table| table.named(name));
        self.local.named(name).iter().chain(shared)
    }

    /// Match the full declaration identity across all arities.
    pub(in crate::compiler::native_ir) fn exact_name(
        &self,
        name: &str,
    ) -> impl Iterator<Item = &Layout> {
        self.named(name)
            .filter(|entry| entry.exact)
            .map(|entry| &entry.layout)
    }

    /// Preserve all aliases. Some callers require uniqueness, others allow
    /// several declarations only when their checked representations agree.
    pub(in crate::compiler::native_ir) fn name_candidates(
        &self,
        name: &str,
        arity: Option<usize>,
    ) -> impl Iterator<Item = &Layout> {
        self.named(name)
            .filter(move |entry| arity.is_none_or(|arity| entry.arity == arity))
            .map(|entry| &entry.layout)
    }

    /// Descriptor contracts need not equal constructor names. As in a
    /// local-first scan, each contract resolves to its first admitted layout.
    pub(in crate::compiler::native_ir) fn canonical(&self, contract: &str) -> Option<&Layout> {
        self.local
            .canonical(contract)
            .or_else(|| self.shared.as_ref()?.canonical(contract))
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

    pub(in crate::compiler::native_ir) fn control_results(
        &self,
        shape: ControlShape,
    ) -> impl Iterator<Item = &CoreType> {
        let shared = self
            .shared
            .as_ref()
            .map_or(&[][..], |table| table.control_results(shape));
        self.local
            .control_results(shape)
            .iter()
            .chain(shared)
            .filter_map(|layout| layout.result_core_type.as_ref())
    }

    /// Cache a physical projection only after the caller has checked the
    /// receiver name. A local variant makes the full result family private.
    /// Insertion invalidates the local index, including these slots.
    pub(super) fn project_field(
        &self,
        result: NativeType,
        field: &str,
        resolve: impl FnOnce() -> Projection,
    ) -> Projection {
        let Some(group) = self
            .local
            .group(result)
            .or_else(|| self.shared.as_ref()?.group(result))
        else {
            return resolve();
        };
        // Any valid projection must exist in the first layout. Index only its
        // declared names so invalid source selectors cannot grow the cache.
        let fields = group.fields.get_or_init(|| {
            group.entries[0]
                .1
                .descriptor
                .fields()
                .iter()
                .filter_map(|field| Some((Box::from(field.name()?), OnceLock::new())))
                .collect()
        });
        match fields.get(field) {
            Some(slot) => slot.get_or_init(resolve).clone(),
            None => resolve(),
        }
    }

    /// Preserve local lookup priority without copying the application index.
    pub(in crate::compiler::native_ir) fn entries_for_result(
        &self,
        result: NativeType,
    ) -> impl Iterator<Item = (&str, &Layout)> {
        self.local
            .matching(result)
            .iter()
            .chain(
                self.shared
                    .iter()
                    .flat_map(move |table| table.matching(result)),
            )
            .map(|(name, layout)| (name.as_ref(), layout))
    }

    pub(in crate::compiler::native_ir) fn for_result(
        &self,
        result: NativeType,
    ) -> impl Iterator<Item = &Layout> {
        self.entries_for_result(result).map(|(_, layout)| layout)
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
        // The frozen table stays valid for other modules on replacement.
        self.local.by_result.take();
        self.local.by_name.take();
        self.local.by_canonical.take();
        self.local.by_control.take();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::native_ir::{
        constructors::{native_application_constructor_layouts, result_core_type_for_native},
        nominal_identity::qualify_application_nominal_types,
        source_constructor_test::checked_source_cores,
    };

    fn compare_scan(layouts: &NativeConstructorLayouts, result: NativeType) {
        compare_names(layouts);
        let expected = layouts
            .iter()
            .filter(|(_, layout)| layout.result == result)
            .map(|((name, _), layout)| (name.as_str(), layout))
            .collect::<Vec<_>>();
        assert_eq!(
            layouts.entries_for_result(result).collect::<Vec<_>>(),
            expected
        );
    }

    fn compare_names(layouts: &NativeConstructorLayouts) {
        for name in [
            "Item",
            "layout.Left.Item",
            "layout.Right.Item",
            "absent.Item",
            "alias",
            "private.alias",
            "Missing",
        ] {
            let expected = layouts
                .iter()
                .filter(|((key, _), _)| key == name)
                .map(|(_, layout)| layout)
                .collect::<Vec<_>>();
            assert_eq!(layouts.exact_name(name).collect::<Vec<_>>(), expected);
            for arity in [None, Some(0), Some(1), Some(2)] {
                let expected = layouts
                    .iter()
                    .filter(|((key, n), _)| {
                        (key == name || key.rsplit('.').next() == Some(name))
                            && arity.is_none_or(|a| a == *n)
                    })
                    .map(|(_, layout)| layout)
                    .collect::<Vec<_>>();
                assert_eq!(
                    layouts.name_candidates(name, arity).collect::<Vec<_>>(),
                    expected
                );
            }
        }
        for layout in layouts.values() {
            let key = layout.descriptor.canonical_type();
            let expected = layouts
                .values()
                .find(|layout| layout.descriptor.canonical_type() == key);
            assert_eq!(layouts.canonical(key), expected);
        }
        assert!(layouts.canonical("unregistered").is_none());
    }

    #[test]
    fn projections_share_only_the_same_checked_layout_family() {
        use super::super::managed_field_projection;

        let mut cores = checked_source_cores(&[
            "module layout.Left. pub struct Item { first: String }. pub check(): Bool -> true.",
            "module layout.Right. pub struct Item { last: Bool }. pub check(): Bool -> false.",
        ]);
        qualify_application_nominal_types(&mut cores);
        let tables = native_application_constructor_layouts(&mut cores).unwrap();
        let original = &tables["layout.Right"];
        let left = original[&("layout.Left.Item".into(), 1)].clone();
        let right = original[&("layout.Right.Item".into(), 1)].clone();
        let read = |table: &NativeConstructorLayouts| {
            managed_field_projection(left.result, None, "first", table)
        };
        let (encoded, ty) = read(original).unwrap();
        assert_eq!(ty, NativeType::StringRef);
        let (named, _) =
            managed_field_projection(left.result, Some("layout.Left.Item"), "first", original)
                .unwrap();
        assert!(Arc::ptr_eq(&encoded, &named));
        let error =
            managed_field_projection(left.result, Some("layout.Right.Item"), "first", original)
                .unwrap_err();
        assert!(error.contains("native_ir.record_identity"));
        let mut local = original.as_ref().clone();
        let alias = ("private.alias".to_string(), 1);
        local.insert(alias.clone(), left.clone());
        assert_eq!(read(&local).unwrap().0, encoded);
        let mut conflict = right.as_ref().clone();
        conflict.result = left.result;
        local.insert(("private.other".into(), 1), Arc::new(conflict));
        assert!(read(&local)
            .unwrap_err()
            .contains("native_ir.field_missing"));
        assert!(Arc::ptr_eq(&read(original).unwrap().0, &encoded));
        local.insert(("private.other".into(), 1), right);
        assert_eq!(read(&local).unwrap().0, encoded);
    }

    #[test]
    fn constructor_names_preserve_arity_and_qualified_owner() {
        let mut cores = checked_source_cores(&[
            "module layout.Left. pub struct Item { first: String }. pub check(): Bool -> true.",
            "module layout.Right. pub struct Item { last: Bool, id: Int }. pub check(): Bool -> false.",
        ]);
        qualify_application_nominal_types(&mut cores);
        let tables = native_application_constructor_layouts(&mut cores).unwrap();
        let layouts = &tables["layout.Left"];
        compare_names(layouts);
        assert_eq!(layouts.exact_name("Item").count(), 1);
        assert_eq!(layouts.name_candidates("Item", Some(1)).count(), 2);
        assert_eq!(layouts.name_candidates("Item", Some(2)).count(), 1);
        assert_eq!(
            layouts.name_candidates("layout.Left.Item", Some(2)).count(),
            0
        );
        assert_eq!(layouts.name_candidates("absent.Item", None).count(), 0);
    }

    #[test]
    fn control_index_shares_only_identical_results_and_tracks_private_replacements() {
        use crate::compiler::native_ir::lowering_test_support::signature_payloads;
        use crate::terlan_typeck::CoreTupleTypeElem::{Field, Type};
        let mut cores = checked_source_cores(&[
            "module layout.Test. pub struct Item { first: String }. pub check(): Bool -> true.",
        ]);
        qualify_application_nominal_types(&mut cores);
        let tables = native_application_constructor_layouts(&mut cores).unwrap();
        let item = &tables["layout.Test"][&("layout.Test.Item".into(), 1)];
        let layout = |result| {
            let mut entry = item.as_ref().clone();
            entry.result_core_type = Some(result);
            Arc::new(entry)
        };
        for payload in signature_payloads() {
            let choice = |label: &str| {
                CoreType::Union(vec![
                    CoreType::AtomLiteral("none".into()),
                    CoreType::Tuple(vec![
                        Type(CoreType::AtomLiteral("some".into())),
                        Field {
                            name: label.into(),
                            ty: payload.clone(),
                        },
                    ]),
                ])
            };
            let first = choice("value");
            let second = choice("other");
            let key = ("original".to_owned(), 1);
            let alias = ("alias".to_owned(), 1);
            let mut layouts = NativeConstructorLayouts::new();
            layouts.insert(key.clone(), layout(first.clone()));
            layouts.insert(alias.clone(), layout(first.clone()));
            let frozen = layouts.freeze();
            let mut private = frozen.clone();
            let pair = ControlShape::Union(2);
            assert_eq!(frozen.control_results(pair).collect::<Vec<_>>(), [&first]);
            assert_eq!(frozen.control_results(ControlShape::Option).count(), 1);
            assert_eq!(private.control_results(ControlShape::Union(3)).count(), 0);
            private.insert(alias, layout(second.clone()));
            assert_eq!(
                private.control_results(pair).collect::<HashSet<_>>(),
                HashSet::from([&first, &second])
            );
            private.insert(
                key,
                layout(CoreType::Apply {
                    constructor: "Option".into(),
                    args: vec![payload.clone()],
                }),
            );
            assert_eq!(private.control_results(pair).collect::<Vec<_>>(), [&second]);
            assert_eq!(private.control_results(ControlShape::Option).count(), 2);
            assert_eq!(frozen.control_results(pair).collect::<Vec<_>>(), [&first]);
        }
    }

    #[test]
    fn result_lookup_matches_scans_across_aliases_and_private_replacement() {
        let mut cores = checked_source_cores(&[
            "module layout.Left. pub struct Item { first: String }. pub check(): Bool -> true.",
            "module layout.Right. pub struct Item { last: Bool }. pub check(): Bool -> false.",
        ]);
        qualify_application_nominal_types(&mut cores);
        let tables = native_application_constructor_layouts(&mut cores).unwrap();
        let mut local = tables["layout.Left"].as_ref().clone();
        let other = &tables["layout.Right"];
        let left_key = ("layout.Left.Item".to_string(), 1);
        let left = local[&left_key].clone();
        let right = other[&("layout.Right.Item".into(), 1)].clone();
        assert_ne!(left.result, right.result);
        let cold = local.clone();
        for result in [left.result, right.result, NativeType::Float] {
            compare_scan(&local, result);
            compare_scan(other, result);
        }
        assert_eq!(cold, local);
        assert!(Arc::ptr_eq(
            local.shared.as_ref().unwrap(),
            other.shared.as_ref().unwrap()
        ));
        assert_eq!(local.for_result(left.result).count(), 2);
        assert_eq!(other.for_result(left.result).count(), 1);

        let mut conflict = left.as_ref().clone();
        conflict.result_core_type = Some(CoreType::Bool);
        let alias = ("private.alias".into(), 1);
        local.insert(alias.clone(), Arc::new(conflict));
        compare_scan(&local, left.result);
        assert_eq!(result_core_type_for_native(left.result, &local), None);
        local.insert(alias, right.clone());
        compare_names(&local);
        assert_eq!(
            result_core_type_for_native(left.result, &local),
            left.result_core_type
        );
        local.insert(left_key.clone(), right.clone());
        assert!(local.shared().is_none());
        assert_eq!(other[&left_key], left);
        for result in [left.result, right.result] {
            compare_scan(&local, result);
            compare_scan(other, result);
        }
        assert_eq!(local.for_result(left.result).count(), 1);
    }
}
