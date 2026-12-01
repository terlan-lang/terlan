//! Evaluates object utility types when the source declaration graph proves the shape.

use super::{
    is_conditional_mapped_dictionary, join, reference, substitute, terlan_type_name, ActiveAliases,
    Evaluator, TsDeclaration, TsTypeRef, MAX_TYPE_RECURSION_DEPTH,
};
use crate::commands::bind::ts_parser_adapter::TsInterfaceMember;
use crate::commands::bind::ts_type_mapping::{TsMappedOptionality, TsPrimitiveType, TsRecordField};
use crate::support::js_binding_registry::RecordKeys;
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Records = BTreeMap<String, RecordDeclaration>;

fn mapped_string_record(value: TsTypeRef, readonly: bool) -> TsTypeRef {
    if readonly {
        TsTypeRef::Generic {
            name: "std.js.ReadonlyRecord".into(),
            args: vec![value],
        }
    } else {
        TsTypeRef::StringRecord(Box::new(value))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct RecordDeclaration {
    pub(super) parameters: Vec<String>,
    pub(super) fields: Vec<TsRecordField>,
    structural: bool,
}

pub(super) fn record_inventory<'a>(
    declarations: impl IntoIterator<Item = &'a TsDeclaration>,
) -> Records {
    declarations
        .into_iter()
        .filter_map(|declaration| {
            let TsDeclaration::Interface(interface) = declaration else {
                return None;
            };
            if !interface.parents.is_empty() && !interface.structural_record {
                return None;
            }
            let fields = interface
                .members
                .iter()
                .map(|member| match member {
                    TsInterfaceMember::Property(property) => Some(TsRecordField {
                        private_symbol: false,
                        name: property.name.clone(),
                        optional: property.optional,
                        readonly: property.readonly,
                        ty: property.ty.clone(),
                    }),
                    _ => None,
                })
                .collect::<Option<_>>()?;
            Some((
                join(&interface.namespace, &terlan_type_name(&interface.name)),
                RecordDeclaration {
                    parameters: interface.type_params.clone(),
                    fields,
                    structural: interface.structural_record,
                },
            ))
        })
        .collect()
}

impl Evaluator {
    /// Retains readable fields with a checked representation across the
    /// unresolved branches of an intersection.
    pub(super) fn intersection_properties(
        &self,
        ty: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<Vec<TsRecordField>> {
        let TsTypeRef::Intersection(parts) = ty else {
            return None;
        };
        let mut fields = BTreeMap::new();
        for part in parts {
            let part = self.operand(part, active);
            let properties = match &part {
                TsTypeRef::Conditional(condition) if condition.inferred_names().is_empty() => {
                    let then_type = self.operand(&condition.then_type, active);
                    let else_type = self.operand(&condition.else_type, active);
                    let then_fields = self.record_fields(&then_type)?;
                    let else_fields = self.record_fields(&else_type)?;
                    let mut properties = BTreeMap::new();
                    for field in &then_fields {
                        let key = field.string_name()?;
                        let binding = else_fields
                            .iter()
                            .find(|other| other.string_name() == Some(key))
                            .and_then(|other| {
                                if other == field {
                                    return Some(field.clone());
                                }
                                let shape = condition.empty_key_object()?;
                                if field.optional
                                    && !other.optional
                                    && &field.ty == shape
                                    && &other.ty == shape
                                {
                                    let mut result = condition.clone();
                                    result.then_type =
                                        union(vec![field.ty.clone(), TsTypeRef::Undefined]);
                                    result.else_type = other.ty.clone();
                                    let mut field = other.clone();
                                    field.ty = TsTypeRef::Conditional(result);
                                    return Some(field);
                                }
                                None
                            });
                        properties.insert(key.to_owned(), binding);
                    }
                    for field in &else_fields {
                        properties
                            .entry(field.string_name()?.to_owned())
                            .or_insert(None);
                    }
                    properties
                }
                _ => self
                    .record_fields(&part)?
                    .into_iter()
                    .map(|field| Some((field.string_name()?.to_owned(), Some(field))))
                    .collect::<Option<BTreeMap<_, _>>>()?,
            };
            for (name, field) in properties {
                if fields.insert(name, field).is_some() {
                    return None;
                }
            }
        }
        Some(fields.into_values().flatten().collect())
    }

    /// Complementary projections of a property-only interface retain every field.
    pub(super) fn complementary_projections(
        &self,
        parts: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        let [left, right] = parts else { return None };
        let select = |part: &TsTypeRef, active: &mut ActiveAliases| match part {
            TsTypeRef::Conditional(condition) => self.select(condition, active),
            TsTypeRef::Pick { .. } | TsTypeRef::Omit { .. } => Some(part.clone()),
            _ => None,
        };
        let (left, right) = (select(left, active)?, select(right, active)?);
        let (source, picked, target, omitted) = match (&left, &right) {
            (
                TsTypeRef::Pick {
                    object: source,
                    keys: picked,
                },
                TsTypeRef::Omit {
                    object: target,
                    keys: omitted,
                },
            )
            | (
                TsTypeRef::Omit {
                    object: target,
                    keys: omitted,
                },
                TsTypeRef::Pick {
                    object: source,
                    keys: picked,
                },
            ) => (source, picked, target, omitted),
            _ => return None,
        };
        let source = self.operand(source, active);
        if source != self.operand(target, active) {
            return None;
        }
        let fields = self.nominal_record_fields(&source)?;
        let picked = self.record_keys(picked, active)?;
        let omitted = self.record_keys(omitted, active)?;
        (picked == omitted
            && picked
                .iter()
                .all(|key| fields.iter().any(|field| field.string_name() == Some(key))))
        .then_some(source)
    }

    pub(super) fn nominal_record_fields(&self, source: &TsTypeRef) -> Option<Vec<TsRecordField>> {
        let (name, arguments) = reference(source)?;
        let record = self.records.get(name)?;
        if !record.structural {
            return None;
        }
        record.instantiate(arguments)
    }

    pub(super) fn record_operation(
        &self,
        ty: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        match ty {
            TsTypeRef::StringKeys(object) => {
                let object = self.operand(object, active);
                Some(match self.object_key_domain(&object, false)? {
                    RecordKeys::All => TsTypeRef::Primitive(TsPrimitiveType::String),
                    RecordKeys::Finite(keys) => {
                        union(keys.into_iter().map(TsTypeRef::StringLiteral).collect())
                    }
                })
            }
            TsTypeRef::Pick { object, keys } | TsTypeRef::Omit { object, keys } => {
                let pick = matches!(ty, TsTypeRef::Pick { .. });
                let keys = self.record_keys(keys, active)?;
                let object = self.operand(object, active);
                if !pick && keys.is_empty() && self.nominal_record_fields(&object).is_some() {
                    return Some(object);
                }
                let mut fields = match self.record_fields(&object) {
                    Some(fields) => fields,
                    None if pick => {
                        let fields = keys
                            .iter()
                            .map(|key| self.selected_field(&object, key, active)?)
                            .collect::<Option<_>>()?;
                        return Some(TsTypeRef::ProjectedRecord(fields));
                    }
                    None => return None,
                };
                fields.retain(|field| {
                    field.string_name().is_some_and(|name| keys.contains(name)) == pick
                });
                if pick && fields.len() != keys.len() {
                    return None;
                }
                if fields.is_empty() {
                    return Some(TsTypeRef::ProjectedRecord(fields));
                }
                Some(if matches!(object, TsTypeRef::ProjectedRecord(_)) {
                    TsTypeRef::ProjectedRecord(fields)
                } else {
                    TsTypeRef::Record(fields)
                })
            }
            TsTypeRef::MappedRecord {
                key,
                keys,
                remap,
                value,
                inherits_optional,
                optionality,
                readonly,
            } => {
                let keys = self.operand(keys, active);
                let dictionary_readonly = match &keys {
                    TsTypeRef::Primitive(TsPrimitiveType::String) => Some(false),
                    TsTypeRef::KeyOf(object) | TsTypeRef::StringKeys(object) => self
                        .operand(object, active)
                        .string_record()
                        .map(|(_, readonly)| readonly && matches!(keys, TsTypeRef::KeyOf(_))),
                    _ => None,
                };
                if let Some(inherited_readonly) = dictionary_readonly {
                    if remap.is_some() || *optionality == TsMappedOptionality::Remove {
                        return None;
                    }
                    let value = self.mapped_value(
                        key,
                        TsTypeRef::Primitive(TsPrimitiveType::String),
                        value,
                        active,
                    );
                    let value = if *optionality == TsMappedOptionality::Add {
                        union(vec![value, TsTypeRef::Undefined])
                    } else {
                        value
                    };
                    return Some(mapped_string_record(
                        value,
                        readonly.unwrap_or(inherited_readonly),
                    ));
                }
                let fields: Vec<(String, bool, bool)> = match &keys {
                    TsTypeRef::KeyOf(object) if *inherits_optional => {
                        let object = self.operand(object, active);
                        if object == TsTypeRef::Object {
                            Vec::new()
                        } else {
                            let fields = self.record_fields(&object)?;
                            if fields.iter().any(|field| field.private_symbol) {
                                return None;
                            }
                            fields
                                .into_iter()
                                .map(|field| (field.name, field.optional, field.readonly))
                                .collect()
                        }
                    }
                    // A substituted key type may have an inherited modifier
                    // contract that is unavailable from the evaluated keys.
                    TsTypeRef::KeyOf(_) if *optionality == TsMappedOptionality::Preserve => {
                        return None;
                    }
                    _ => self
                        .record_keys(&keys, active)?
                        .into_iter()
                        .map(|name| (name, false, false))
                        .collect(),
                };
                let mut projected = Vec::new();
                let mut seen = BTreeSet::new();
                for (name, optional, inherited_readonly) in fields {
                    let input = TsTypeRef::StringLiteral(name);
                    let names = match remap {
                        Some(remap) => {
                            let outputs = self.mapped_value(key, input.clone(), remap, active);
                            self.record_keys(&outputs, active)?
                        }
                        None => self.record_keys(&input, active)?,
                    };
                    if names.is_empty() {
                        continue;
                    }
                    let ty = self.mapped_value(key, input, value, active);
                    let optional = self.mapped_optionality(*optionality, optional, &ty)?;
                    for name in names {
                        if !seen.insert(name.clone()) {
                            return None;
                        }
                        projected.push(TsRecordField {
                            private_symbol: false,
                            name,
                            optional,
                            readonly: readonly.unwrap_or(inherited_readonly),
                            ty: ty.clone(),
                        });
                    }
                }
                Some(TsTypeRef::ProjectedRecord(projected))
            }
            TsTypeRef::Partial(object) => {
                let object = self.operand(object, active);
                if let Some((value, readonly)) = object.string_record() {
                    return Some(mapped_string_record(
                        union(vec![value.clone(), TsTypeRef::Undefined]),
                        readonly,
                    ));
                }
                if object == TsTypeRef::Object {
                    return Some(TsTypeRef::ProjectedRecord(Vec::new()));
                }
                if self
                    .nominal_record_fields(&object)
                    .is_some_and(|fields| fields.iter().all(|field| field.optional))
                {
                    return Some(object);
                }
                let mut fields = self.record_fields(&object)?;
                for field in &mut fields {
                    field.optional = true;
                }
                Some(TsTypeRef::ProjectedRecord(fields))
            }
            TsTypeRef::KeyedRecord { keys, value } => {
                let domain = self.operand(keys, active);
                if domain == TsTypeRef::Primitive(TsPrimitiveType::String) {
                    return Some(TsTypeRef::StringRecord(value.clone()));
                }
                if domain.index_key_domains().is_some() {
                    return Some(TsTypeRef::KeyedRecord {
                        keys: Box::new(domain),
                        value: value.clone(),
                    });
                }
                let keys = self.record_keys(&domain, active)?;
                Some(TsTypeRef::ProjectedRecord(
                    keys.into_iter()
                        .map(|name| TsRecordField {
                            private_symbol: false,
                            name,
                            optional: false,
                            readonly: false,
                            ty: value.as_ref().clone(),
                        })
                        .collect(),
                ))
            }
            TsTypeRef::Indexed { object, index } => {
                let object = self.operand(object, active);
                let index = self.operand(index, active);
                if let TsTypeRef::StringRecord(value) = &object {
                    if index == TsTypeRef::Primitive(TsPrimitiveType::String)
                        || matches!(&index, TsTypeRef::KeyOf(source) | TsTypeRef::StringKeys(source)
                            if matches!(self.operand(source, active), TsTypeRef::StringRecord(_)))
                    {
                        return Some(value.as_ref().clone());
                    }
                }
                let keys = self.record_keys(&index, active)?;
                self.indexed_fields(&object, &keys, active)
            }
            TsTypeRef::NonNullable(value) => self.non_nullable(value, active),
            TsTypeRef::Intersection(parts) => self.record_intersection(parts, active),
            _ => None,
        }
    }

    fn non_nullable(&self, value: &TsTypeRef, active: &mut ActiveAliases) -> Option<TsTypeRef> {
        if let TsTypeRef::Union(arms) = value {
            return Some(union(
                arms.iter()
                    .map(|arm| self.non_nullable(arm, active))
                    .collect::<Option<_>>()?,
            ));
        }
        if let Some(expanded @ TsTypeRef::Union(_)) = self.expand(value, active, false) {
            if active.record_depth >= MAX_TYPE_RECURSION_DEPTH {
                return None;
            }
            // Evaluate each member while it still names any concrete alias.
            active.record_depth += 1;
            let result = self.non_nullable(&expanded, active);
            active.record_depth -= 1;
            return result;
        }
        let resolved = self.operand(value, active);
        if resolved.record_fields().is_some()
            && reference(value).is_some_and(|(name, _)| {
                self.aliases
                    .get(name)
                    .is_some_and(|alias| is_conditional_mapped_dictionary(&alias.ty))
            })
        {
            // The closed dictionary already excludes null and undefined.
            return Some(value.clone());
        }
        if matches!(resolved, TsTypeRef::Tuple(_) | TsTypeRef::ReadonlyTuple(_))
            && reference(value).is_some_and(|(name, _)| self.aliases.contains_key(name))
        {
            // A tuple is already non-nullish. Keep the declaration's name so
            // the binding can use the tuple's checked JavaScript constructor.
            return Some(value.clone());
        }
        remove_nullish(resolved, &self.interfaces)
    }

    pub(super) fn mapped_value(
        &self,
        key: &str,
        domain: TsTypeRef,
        value: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> TsTypeRef {
        let mut value = value.clone();
        substitute(&mut value, &BTreeMap::from([(key.into(), domain)]));
        self.operand(&value, active)
    }

    fn mapped_optionality(
        &self,
        modifier: TsMappedOptionality,
        inherited: bool,
        value: &TsTypeRef,
    ) -> Option<bool> {
        match modifier {
            TsMappedOptionality::Preserve => Some(inherited),
            TsMappedOptionality::Add => Some(true),
            // With -? on an inherited optional field, an explicit undefined
            // can depend on exactOptionalPropertyTypes. Only project when its
            // absence is proved from the resulting type.
            TsMappedOptionality::Remove if inherited && !self.excludes_undefined(value) => None,
            TsMappedOptionality::Remove => Some(false),
        }
    }

    fn excludes_undefined(&self, ty: &TsTypeRef) -> bool {
        use TsTypeRef::*;
        match ty {
            Primitive(kind) => *kind != TsPrimitiveType::Void,
            Never
            | Null
            | Object
            | StringLiteral(_)
            | NumberLiteral(_)
            | BooleanLiteral(_)
            | BrandedPrimitive { .. }
            | Record(_)
            | HostRecord(_)
            | ProjectedRecord(_)
            | StringRecord(_)
            | Array(_)
            | ReadonlyArray(_)
            | Tuple(_)
            | ReadonlyTuple(_)
            | Callback { .. }
            | MethodCallback { .. } => true,
            Union(items) => items.iter().all(|item| self.excludes_undefined(item)),
            Named(name) | Generic { name, .. } => self.interfaces.contains(name),
            _ => false,
        }
    }

    pub(super) fn record_keys(
        &self,
        keys: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<BTreeSet<String>> {
        match self.operand(keys, active) {
            key_type @ (TsTypeRef::KeyOf(_) | TsTypeRef::StringKeys(_)) => {
                let (object, exact) = match key_type {
                    TsTypeRef::KeyOf(object) => (object, true),
                    TsTypeRef::StringKeys(object) => (object, false),
                    _ => unreachable!(),
                };
                let record = self.operand(&object, active);
                match self.object_key_domain(&record, exact)? {
                    RecordKeys::Finite(keys) => Some(keys),
                    RecordKeys::All => None,
                }
            }
            TsTypeRef::Intersection(parts) => {
                let string = TsTypeRef::Primitive(TsPrimitiveType::String);
                let only_strings = parts.contains(&string);
                let mut finite_parts = parts.iter().filter(|part| **part != string);
                let mut keys_for = |part: &TsTypeRef| {
                    if let TsTypeRef::KeyOf(object) = part {
                        if only_strings {
                            return self
                                .record_keys(&TsTypeRef::StringKeys(object.clone()), active);
                        }
                    }
                    self.record_keys(part, active)
                };
                let mut keys = keys_for(finite_parts.next()?)?;
                for part in finite_parts {
                    let other = keys_for(part)?;
                    keys.retain(|key| other.contains(key));
                }
                Some(keys)
            }
            other => literal_keys(&other),
        }
    }

    // Extracting string keys allows dictionary indexes to contribute the
    // entire string domain without assuming anything about other key kinds.
    pub(super) fn string_key_domain(
        &self,
        keys: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<RecordKeys> {
        match keys {
            TsTypeRef::KeyOf(object) | TsTypeRef::StringKeys(object) => {
                let object = self.operand(object, active);
                self.object_key_domain(&object, false)
            }
            TsTypeRef::Primitive(TsPrimitiveType::String) => Some(RecordKeys::All),
            TsTypeRef::Intersection(parts) => {
                let mut shared = RecordKeys::All;
                for part in parts {
                    shared.intersect(self.string_key_domain(part, active)?);
                }
                Some(shared)
            }
            _ => literal_keys(keys).map(RecordKeys::Finite),
        }
    }

    fn object_key_domain(&self, object: &TsTypeRef, exact: bool) -> Option<RecordKeys> {
        match object {
            TsTypeRef::Object | TsTypeRef::Unknown => Some(RecordKeys::Finite(BTreeSet::new())),
            TsTypeRef::Union(arms) => {
                // A key of a union must be present in every possible object.
                let mut common = RecordKeys::All;
                for arm in arms {
                    common.intersect(self.object_key_domain(arm, exact)?);
                }
                Some(common)
            }
            TsTypeRef::Never if !exact => Some(RecordKeys::All),
            dictionary if !exact && dictionary.string_record().is_some() => Some(RecordKeys::All),
            _ => {
                let fields = self.record_fields(object)?;
                if exact && fields.iter().any(|field| field.private_symbol) {
                    return None;
                }
                Some(RecordKeys::Finite(
                    fields
                        .into_iter()
                        .filter_map(|field| (!field.private_symbol).then_some(field.name))
                        .collect(),
                ))
            }
        }
    }

    pub(super) fn record_fields(&self, object: &TsTypeRef) -> Option<Vec<TsRecordField>> {
        if let Some(fields) = object.record_fields() {
            return Some(fields.to_vec());
        }
        if let TsTypeRef::Intersection(parts) = object {
            if let [TsTypeRef::Object, record] = parts.as_slice() {
                return record.record_fields().map(<[_]>::to_vec);
            }
        }
        if let Some(object) = super::super::readonly_objects::object(object) {
            let mut fields = self.record_fields(object)?;
            for field in &mut fields {
                field.readonly = true;
            }
            return Some(fields);
        }
        let (name, args) = reference(object)?;
        if let Some(record) = self.records.get(name) {
            return record.instantiate(args);
        }
        if !args.is_empty() {
            return None;
        }
        super::super::browser_heritage::dictionary(name)?
            .iter()
            .map(|member| match member {
                TsInterfaceMember::Property(property) => Some(TsRecordField {
                    private_symbol: false,
                    name: property.name.clone(),
                    optional: property.optional,
                    readonly: property.readonly,
                    ty: property.ty.clone(),
                }),
                _ => None,
            })
            .collect()
    }

    pub(super) fn structural_record_fields(
        &self,
        object: &TsTypeRef,
    ) -> Option<Vec<TsRecordField>> {
        let (name, args) = reference(object)?;
        let declaration = self.records.get(name)?;
        if !declaration.structural {
            return None;
        }
        declaration.instantiate(args)
    }

    fn indexed_fields(
        &self,
        object: &TsTypeRef,
        keys: &BTreeSet<String>,
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        if let Some((value, _)) = object.string_record() {
            return Some(if keys.is_empty() {
                TsTypeRef::Never
            } else {
                value.clone()
            });
        }
        let values = if let TsTypeRef::Union(objects) = object {
            objects
                .iter()
                .map(|object| self.indexed_fields(object, keys, active))
                .collect::<Option<Vec<_>>>()?
        } else {
            let fields = self.record_fields(object);
            keys.iter()
                .map(|key| {
                    let field = match &fields {
                        Some(fields) => fields
                            .iter()
                            .find(|field| field.string_name() == Some(key))?
                            .clone(),
                        None => self.selected_field(object, key, active)??,
                    };
                    Some(if field.optional {
                        union(vec![field.ty, TsTypeRef::Undefined])
                    } else {
                        field.ty
                    })
                })
                .collect::<Option<_>>()?
        };
        Some(union(values))
    }

    /// Returns one known field, known absence, or no proof for this key.
    pub(super) fn selected_field(
        &self,
        object: &TsTypeRef,
        name: &str,
        active: &mut ActiveAliases,
    ) -> Option<Option<TsRecordField>> {
        if let Some(fields) = self.record_fields(object) {
            return Some(
                fields
                    .into_iter()
                    .find(|field| field.string_name() == Some(name)),
            );
        }
        match object {
            TsTypeRef::Named(owner) => super::super::browser_heritage::property(owner, name),
            TsTypeRef::Intersection(parts) => {
                let mut result: Option<TsRecordField> = None;
                for part in parts {
                    let part = self.operand(part, active);
                    if let Some(field) = self.selected_field(&part, name, active)? {
                        if let Some(previous) = &mut result {
                            if !same_field_type(&previous.ty, &field.ty) {
                                return None;
                            }
                            previous.optional &= field.optional;
                        } else {
                            result = Some(field);
                        }
                    }
                }
                Some(result)
            }
            TsTypeRef::Partial(body) => {
                let body = self.operand(body, active);
                Some(self.selected_field(&body, name, active)?.map(|mut field| {
                    field.optional = true;
                    field
                }))
            }
            TsTypeRef::KeyedRecord { keys, value } => {
                let keys = self.operand(keys, active);
                let name_type = TsTypeRef::StringLiteral(name.into());
                Some(
                    self.extends(&name_type, &keys, active)?
                        .then(|| TsRecordField {
                            private_symbol: false,
                            name: name.into(),
                            optional: false,
                            readonly: false,
                            ty: self.operand(value, active),
                        }),
                )
            }
            TsTypeRef::MappedRecord {
                key,
                keys,
                remap,
                value,
                inherits_optional,
                optionality,
                readonly,
            } if remap
                .as_deref()
                .is_none_or(|remap| super::mapped_objects::filters_keys(remap, key)) =>
            {
                let source = match self.operand(keys, active) {
                    TsTypeRef::KeyOf(owner) => {
                        let owner = self.operand(&owner, active);
                        self.selected_field(&owner, name, active).map(|field| {
                            field
                                .map(|field| (*inherits_optional && field.optional, field.readonly))
                        })
                    }
                    TsTypeRef::StringKeys(owner) => {
                        let owner = self.operand(&owner, active);
                        self.selected_field(&owner, name, active)
                            .map(|field| field.map(|_| (false, false)))
                    }
                    keys => self
                        .record_keys(&keys, active)
                        .map(|keys| keys.contains(name).then_some((false, false))),
                };
                if source == Some(None) {
                    return Some(None);
                }
                let input = TsTypeRef::StringLiteral(name.into());
                if let Some(remap) = remap {
                    let output = self.mapped_value(key, input.clone(), remap, active);
                    if output == TsTypeRef::Never {
                        return Some(None);
                    }
                    if output != input {
                        return None;
                    }
                }
                let ty = self.mapped_value(key, input, value, active);
                let (optional, inherited_readonly) = source??;
                Some(Some(TsRecordField {
                    private_symbol: false,
                    name: name.into(),
                    optional: self.mapped_optionality(*optionality, optional, &ty)?,
                    readonly: readonly.unwrap_or(inherited_readonly),
                    ty,
                }))
            }
            _ => None,
        }
    }

    fn record_intersection(
        &self,
        parts: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        const MAX_VARIANTS: usize = 64;
        let mut variants = vec![Vec::new()];
        let mut projected = false;
        let mut object = false;
        let mut dictionary = None;
        for part in parts {
            let part = self.operand(part, active);
            let alternatives = match part {
                TsTypeRef::Object => {
                    object = true;
                    continue;
                }
                TsTypeRef::Unknown => continue,
                part if part.string_record().is_some() => {
                    if dictionary.replace(part).is_some() {
                        return None;
                    }
                    continue;
                }
                TsTypeRef::Union(alternatives) => alternatives,
                other => vec![other],
            };
            if variants.len().saturating_mul(alternatives.len()) > MAX_VARIANTS {
                return None;
            }
            projected |= alternatives
                .iter()
                .any(|alternative| matches!(alternative, TsTypeRef::ProjectedRecord(_)));
            let records = alternatives
                .iter()
                .map(|alternative| self.record_fields(alternative))
                .collect::<Option<Vec<_>>>()?;
            variants = variants
                .iter()
                .flat_map(|variant| records.iter().map(|record| merge_fields(variant, record)))
                .collect();
        }
        if let Some(dictionary) = dictionary {
            // Object and empty records add no constraints to a dictionary.
            return (!variants.is_empty() && variants.iter().all(Vec::is_empty))
                .then_some(dictionary);
        }
        if variants.iter().any(Vec::is_empty) {
            if variants.iter().all(Vec::is_empty) {
                if object {
                    return Some(TsTypeRef::Object);
                }
                if projected {
                    return Some(TsTypeRef::ProjectedRecord(Vec::new()));
                }
            }
            return None;
        }
        let record = if projected {
            TsTypeRef::ProjectedRecord
        } else {
            TsTypeRef::Record
        };
        Some(union(
            variants
                .into_iter()
                .map(|fields| {
                    if active.preserve_object_bounds
                        && object
                        && fields.iter().all(|field| field.optional)
                    {
                        // An object intersection is not a weak TypeScript type.
                        TsTypeRef::Intersection(vec![TsTypeRef::Object, record(fields)])
                    } else {
                        record(fields)
                    }
                })
                .collect(),
        ))
    }
}

impl RecordDeclaration {
    fn instantiate(&self, args: &[TsTypeRef]) -> Option<Vec<TsRecordField>> {
        if self.parameters.len() != args.len() {
            return None;
        }
        let replacements = self
            .parameters
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        let mut fields = self.fields.clone();
        for field in &mut fields {
            substitute(&mut field.ty, &replacements);
        }
        Some(fields)
    }
}

fn literal_keys(ty: &TsTypeRef) -> Option<BTreeSet<String>> {
    match ty {
        TsTypeRef::StringLiteral(key) => Some(BTreeSet::from([key.clone()])),
        TsTypeRef::Union(keys) => keys
            .iter()
            .map(|key| match key {
                TsTypeRef::StringLiteral(key) => Some(key.clone()),
                _ => None,
            })
            .collect(),
        TsTypeRef::Never => Some(BTreeSet::new()),
        _ => None,
    }
}

fn merge_fields(left: &[TsRecordField], right: &[TsRecordField]) -> Vec<TsRecordField> {
    let mut merged = left.to_vec();
    for field in right {
        if let Some(previous) = merged.iter_mut().find(|previous| previous.same_key(field)) {
            previous.optional &= field.optional;
            previous.readonly &= field.readonly;
            if field.ty == TsTypeRef::Never {
                previous.ty = TsTypeRef::Never;
            } else if previous.ty != TsTypeRef::Never && previous.ty != field.ty {
                previous.ty = TsTypeRef::Intersection(vec![previous.ty.clone(), field.ty.clone()]);
            }
        } else {
            merged.push(field.clone());
        }
    }
    merged
}

fn remove_nullish(value: TsTypeRef, interfaces: &BTreeSet<String>) -> Option<TsTypeRef> {
    match value {
        TsTypeRef::Null | TsTypeRef::Undefined => Some(TsTypeRef::Never),
        TsTypeRef::Primitive(TsPrimitiveType::Void) => None,
        TsTypeRef::Union(members) => Some(union(
            members
                .into_iter()
                .map(|member| remove_nullish(member, interfaces))
                .collect::<Option<_>>()?,
        )),
        TsTypeRef::Never
        | TsTypeRef::Primitive(_)
        | TsTypeRef::BrandedPrimitive { .. }
        | TsTypeRef::StringLiteral(_)
        | TsTypeRef::TemplateLiteral { .. }
        | TsTypeRef::NumberLiteral(_)
        | TsTypeRef::BooleanLiteral(_)
        | TsTypeRef::Record(_)
        | TsTypeRef::ProjectedRecord(_)
        | TsTypeRef::StringRecord(_)
        | TsTypeRef::Array(_)
        | TsTypeRef::ReadonlyArray(_)
        | TsTypeRef::Tuple(_)
        | TsTypeRef::ReadonlyTuple(_)
        | TsTypeRef::Callback { .. }
        | TsTypeRef::MethodCallback { .. }
        | TsTypeRef::RestCallback { .. }
        | TsTypeRef::PredicateCallback { .. }
        | TsTypeRef::Constructor(_)
        | TsTypeRef::Object
        | TsTypeRef::Any => Some(value),
        value
            if super::super::readonly_objects::object(&value).is_some_and(|object| {
                object.record_fields().is_some()
                    || matches!(object, TsTypeRef::StringRecord(_))
                    || matches!(object, TsTypeRef::Generic { name, .. } if name == "std.js.Record")
            }) =>
        {
            Some(value)
        }
        TsTypeRef::Named(ref name) | TsTypeRef::Generic { ref name, .. }
            if interfaces.contains(name) =>
        {
            Some(value)
        }
        _ => None,
    }
}

/// Compares known field types without making union order part of the type.
pub(super) fn same_field_type(left: &TsTypeRef, right: &TsTypeRef) -> bool {
    use TsTypeRef::*;
    if left == right {
        return true;
    }
    let same_parameters = |left: &[TsTypeRef], right: &[TsTypeRef]| {
        left.len() == right.len()
            && left
                .iter()
                .zip(right)
                .all(|(left, right)| same_field_type(left, right))
    };
    match (left, right) {
        (Union(left), Union(right)) => {
            let within = |values: &[TsTypeRef], domain: &[TsTypeRef]| {
                values
                    .iter()
                    .all(|value| domain.iter().any(|other| same_field_type(value, other)))
            };
            within(left, right) && within(right, left)
        }
        (
            Callback {
                params: left,
                return_type: left_result,
            },
            Callback {
                params: right,
                return_type: right_result,
            },
        )
        | (
            MethodCallback {
                params: left,
                return_type: left_result,
            },
            MethodCallback {
                params: right,
                return_type: right_result,
            },
        ) => same_parameters(left, right) && same_field_type(left_result, right_result),
        (
            Generic {
                name: left_name,
                args: left,
            },
            Generic {
                name: right_name,
                args: right,
            },
        ) => left_name == right_name && same_parameters(left, right),
        (Array(left), Array(right)) | (ReadonlyArray(left), ReadonlyArray(right)) => {
            same_field_type(left, right)
        }
        _ => false,
    }
}

pub(in crate::commands::bind) fn union(members: Vec<TsTypeRef>) -> TsTypeRef {
    let mut distinct = Vec::new();
    for member in members.into_iter().flat_map(|member| match member {
        TsTypeRef::Union(members) => members,
        member => vec![member],
    }) {
        if member != TsTypeRef::Never && !distinct.contains(&member) {
            distinct.push(member);
        }
    }
    match distinct.len() {
        0 => TsTypeRef::Never,
        1 => distinct.pop().unwrap(),
        _ => TsTypeRef::Union(distinct),
    }
}
