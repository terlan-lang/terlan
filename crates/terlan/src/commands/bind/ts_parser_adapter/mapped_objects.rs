//! Exposes finite optional fields proved by TypeScript mapped declarations.

use super::*;
use crate::commands::bind::ts_parser_adapter::declarations::{
    TsInterfaceDeclaration, TsParseError, TsPropertyDeclaration, TsUnsupportedMember,
};

pub(super) fn has_remap(ty: &mut TsTypeRef) -> bool {
    if matches!(ty, TsTypeRef::MappedRecord { remap: Some(_), .. }) {
        return true;
    }
    let mut remapped = false;
    ty.for_each_child_mut(|child| remapped |= has_remap(child));
    remapped
}

impl Evaluator {
    pub(super) fn project_mapped_objects(&self, declarations: &mut [TsDeclaration]) {
        let mut projections = BTreeMap::new();
        for declaration in declarations.iter_mut() {
            let TsDeclaration::TypeAlias(alias) = declaration else {
                continue;
            };
            let name = join(&alias.namespace, &terlan_type_name(&alias.name));
            if !self.remapped_aliases.contains(&name) {
                continue;
            }
            let Some((fields, partial)) = self.optional_surface(&alias.ty) else {
                continue;
            };
            let mut members: Vec<_> = fields
                .iter()
                .map(|field| {
                    TsInterfaceMember::Property(TsPropertyDeclaration {
                        name: field.name.clone(),
                        computed_key: None,
                        doc: None,
                        readonly: false,
                        optional: true,
                        ty: field.ty.clone(),
                    })
                })
                .collect();
            if partial {
                members.push(TsInterfaceMember::Unsupported(TsUnsupportedMember {
                    source: "mapped_fields".into(),
                    optional_property: true,
                    reason: "ts_bindgen.partial_mapped_object",
                    detail: "other mapped fields require an unresolved key domain".into(),
                }));
            }
            projections.insert(name, fields);
            *declaration = TsDeclaration::Interface(Box::new(TsInterfaceDeclaration {
                parents: Vec::new(),
                plain_record: false,
                implicit_index_signatures: false,
                structural_record: false,
                partial_projection: None,
                constructor_object_bounds: Vec::new(),
                type_constraints: alias.type_constraints.clone(),
                raw_record_constructor: false,
                alias: Some(TsInterfaceAlias::Object {
                    fallback: TsParseError {
                        reason: "ts_bindgen.unsupported_type",
                        message: "mapped objects require the declaration graph".into(),
                    },
                }),
                namespace: alias.namespace.clone(),
                name: alias.name.clone(),
                doc: alias.doc.clone(),
                type_params: alias.type_params.clone(),
                type_defaults: alias.type_defaults.clone(),
                members,
            }));
        }

        // Only closed applications that satisfy the original TypeScript bounds
        // get constructors. They still alias the generic binding type.
        for declaration in declarations.iter_mut() {
            let TsDeclaration::TypeAlias(alias) = declaration else {
                continue;
            };
            if alias.imported || !alias.type_params.is_empty() {
                continue;
            }
            let source_name = join(&alias.namespace, &terlan_type_name(&alias.name));
            let selection = self
                .aliases
                .get(&source_name)
                .and_then(|alias| selected_keys(&alias.ty));
            let input = selection.map_or(&alias.ty, |(object, _)| object);
            let Some((name, args)) = reference(input) else {
                continue;
            };
            let Some(fields) = projections.get(name) else {
                continue;
            };
            let original = &self.aliases[name];
            let mut active = ActiveAliases::default();
            if args.len() != original.type_params.len() {
                continue;
            }
            let substitutions = original
                .type_params
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect();
            if self.satisfies_bounds(
                &original.type_params,
                &original.type_constraints,
                &substitutions,
                &mut active,
            ) {
                if let Some((object, keys)) = selection {
                    if let Some(selected) = self.selected_optional_fields(object, keys, &mut active)
                    {
                        alias.ty = object.clone();
                        alias.record_fields = selected;
                        alias.record_selection = true;
                        let object = self.operand(&alias.ty, &mut active);
                        alias
                            .indexed_methods
                            .extend(self.optional_template_indexes(&object, &mut active));
                    }
                } else {
                    alias.record_fields.clone_from(fields);
                    for field in &mut alias.record_fields {
                        substitute(&mut field.ty, &substitutions);
                    }
                    let object = self.operand(input, &mut active);
                    alias
                        .indexed_methods
                        .extend(self.optional_template_indexes(&object, &mut active));
                    alias.record_getters = self.browser_optional_fields(&object, &mut active);
                    alias
                        .record_getters
                        .retain(|field| !fields.iter().any(|existing| existing.name == field.name));
                    alias
                        .record_fields
                        .extend(alias.record_getters.iter().cloned());
                }
            }
        }
    }

    /// A template index keeps its declared value type only when all other
    /// intersection arms are proved disjoint from its keys.
    fn optional_template_indexes(
        &self,
        object: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Vec<TsMethodDeclaration> {
        use crate::support::js_binding_registry::template_index_name;
        let parts = match object {
            TsTypeRef::Intersection(parts) => parts.as_slice(),
            other => std::slice::from_ref(other),
        };
        let parts = parts
            .iter()
            .map(|part| self.operand(part, active))
            .collect::<Vec<_>>();
        let mut methods = Vec::new();
        for (owner, part) in parts.iter().enumerate() {
            let TsTypeRef::Partial(body) = part else {
                continue;
            };
            let TsTypeRef::KeyedRecord { keys, value } = body.as_ref() else {
                continue;
            };
            let keys = self.operand(keys, active);
            let domains = match &keys {
                TsTypeRef::Union(arms) => arms.as_slice(),
                other => std::slice::from_ref(other),
            };
            for key in domains {
                let Some((prefix, suffix)) = key.index_template() else {
                    continue;
                };
                if !parts.iter().enumerate().all(|(index, part)| {
                    index == owner || self.excludes_template(part, prefix, suffix, active)
                }) {
                    continue;
                }
                let mut value = self.operand(value, active);
                self.project_js_references(&mut value, active);
                let value = self.raw_host_value(
                    &union(vec![value, TsTypeRef::Undefined]),
                    &mut BTreeSet::new(),
                );
                methods.push(TsMethodDeclaration::index(
                    template_index_name(prefix, suffix),
                    key.clone(),
                    value,
                    false,
                    None,
                ));
            }
        }
        methods
    }

    fn excludes_template(
        &self,
        part: &TsTypeRef,
        prefix: &str,
        suffix: &str,
        active: &mut ActiveAliases,
    ) -> bool {
        let matches = |key: &str| {
            key.strip_prefix(prefix)
                .is_some_and(|rest| rest.ends_with(suffix))
        };
        if let Some(fields) = self.record_fields(part) {
            return fields
                .iter()
                .all(|field| !field.string_name().is_some_and(matches));
        }
        let TsTypeRef::Partial(body) = part else {
            return false;
        };
        match body.as_ref() {
            TsTypeRef::KeyedRecord { keys, .. } => {
                let keys = self.operand(keys, active);
                let domains = match &keys {
                    TsTypeRef::Union(arms) => arms.as_slice(),
                    other => std::slice::from_ref(other),
                };
                domains.iter().all(|domain| match domain {
                    TsTypeRef::StringLiteral(key) => !matches(key),
                    _ => domain
                        .index_template()
                        .is_some_and(|(other_prefix, other_suffix)| {
                            !(prefix.starts_with(other_prefix) || other_prefix.starts_with(prefix))
                                || !(suffix.ends_with(other_suffix)
                                    || other_suffix.ends_with(suffix))
                        }),
                })
            }
            TsTypeRef::MappedRecord {
                key, keys, remap, ..
            } if remap
                .as_deref()
                .is_none_or(|remap| filters_keys(remap, key)) =>
            {
                let keys = self.operand(keys, active);
                match keys {
                    TsTypeRef::KeyOf(owner) | TsTypeRef::StringKeys(owner) => {
                        let owner = self.operand(&owner, active);
                        if let TsTypeRef::Named(name) = &owner {
                            if super::super::browser_heritage::excludes_string_keys(name, matches) {
                                return true;
                            }
                        }
                        self.record_fields(&owner).is_some_and(|fields| {
                            fields
                                .iter()
                                .all(|field| !field.string_name().is_some_and(matches))
                        })
                    }
                    keys => self
                        .record_keys(&keys, active)
                        .is_some_and(|keys| keys.iter().all(|key| !matches(key))),
                }
            }
            _ => false,
        }
    }

    fn selected_optional_fields(
        &self,
        object: &TsTypeRef,
        keys: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<Vec<TsRecordField>> {
        let keys = self.record_keys(keys, active)?;
        if keys.is_empty() {
            return None;
        }
        let object = self.operand(object, active);
        keys.iter()
            .map(|key| {
                let mut field = self.selected_field(&object, key, active)??;
                if !field.optional {
                    return None;
                }
                self.project_js_references(&mut field.ty, active);
                Some(field)
            })
            .collect()
    }

    fn optional_surface(&self, ty: &TsTypeRef) -> Option<(Vec<TsRecordField>, bool)> {
        let parts = match ty {
            TsTypeRef::Intersection(parts) => parts.as_slice(),
            other => std::slice::from_ref(other),
        };
        let mut active = ActiveAliases::default();
        let mut known = BTreeMap::<String, TsRecordField>::new();
        let mut rejected = BTreeSet::new();
        let mut open = Vec::new();
        for part in parts {
            let part = self.operand(part, &mut active);
            if let Some(fields) = part.record_fields() {
                for field in fields.iter().filter(|field| !field.private_symbol) {
                    if !field.optional {
                        return None;
                    }
                    if known
                        .get(&field.name)
                        .is_some_and(|existing| existing != field)
                    {
                        rejected.insert(field.name.clone());
                    }
                    known.insert(field.name.clone(), field.clone());
                }
            } else if matches!(&part, TsTypeRef::Partial(_)) {
                open.push(part);
            } else {
                return None;
            }
        }
        let partial = !open.is_empty() || !rejected.is_empty();
        known.retain(|key, _| {
            !rejected.contains(key)
                && open
                    .iter()
                    .all(|part| self.excludes_optional_key(part, key, &mut active))
        });
        for field in known.values_mut() {
            self.project_js_references(&mut field.ty, &mut active);
        }
        (!known.is_empty()).then(|| (known.into_values().collect(), partial))
    }

    /// Recover finite browser properties after the mapped input becomes concrete.
    /// Each property still needs an exact proof across every intersection arm.
    fn browser_optional_fields(
        &self,
        object: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Vec<TsRecordField> {
        let parts = match object {
            TsTypeRef::Intersection(parts) => parts.as_slice(),
            other => std::slice::from_ref(other),
        };
        let parts = parts
            .iter()
            .map(|part| self.operand(part, active))
            .collect::<Vec<_>>();
        let mut names = BTreeSet::new();
        for part in &parts {
            let TsTypeRef::Partial(body) = part else {
                continue;
            };
            let TsTypeRef::MappedRecord {
                key, keys, remap, ..
            } = body.as_ref()
            else {
                continue;
            };
            if remap
                .as_deref()
                .is_some_and(|remap| !filters_keys(remap, key))
            {
                continue;
            }
            if let TsTypeRef::KeyOf(owner) | TsTypeRef::StringKeys(owner) =
                self.operand(keys, active)
            {
                if let TsTypeRef::Named(owner) = self.operand(&owner, active) {
                    names.extend(super::super::browser_heritage::property_names(&owner));
                }
            }
        }
        if names.is_empty() {
            return Vec::new();
        }
        for part in &parts {
            if let Some(fields) = part.record_fields() {
                names.extend(
                    fields
                        .iter()
                        .filter_map(|field| field.string_name().map(str::to_owned)),
                );
            }
        }
        names
            .into_iter()
            .filter_map(|name| {
                let mut field: Option<TsRecordField> = None;
                for part in &parts {
                    if let Some(mut candidate) = self.selected_field(part, &name, active)? {
                        candidate.ty = self.operand(&candidate.ty, active);
                        if !candidate.optional
                            || field.as_ref().is_some_and(|existing| {
                                !super::structural_types::same_field_type(
                                    &existing.ty,
                                    &candidate.ty,
                                )
                            })
                        {
                            return None;
                        }
                        field = Some(candidate);
                    }
                }
                let mut field = field?;
                self.project_js_references(&mut field.ty, active);
                field.ty = self.raw_host_value(&field.ty, &mut BTreeSet::new());
                Some(field)
            })
            .collect()
    }

    fn excludes_optional_key(
        &self,
        part: &TsTypeRef,
        name: &str,
        active: &mut ActiveAliases,
    ) -> bool {
        let TsTypeRef::Partial(body) = part else {
            return false;
        };
        let name = TsTypeRef::StringLiteral(name.into());
        match body.as_ref() {
            TsTypeRef::MappedRecord {
                key,
                remap: Some(remap),
                ..
            } if filters_keys(remap, key) => {
                self.mapped_value(key, name, remap, active) == TsTypeRef::Never
            }
            TsTypeRef::KeyedRecord { keys, .. } => {
                let keys = self.operand(keys, active);
                self.extends(&name, &keys, active) == Some(false)
            }
            _ => false,
        }
    }
}

/// An intersection with a pick of itself retains the same TypeScript type.
fn selected_keys(ty: &TsTypeRef) -> Option<(&TsTypeRef, &TsTypeRef)> {
    let TsTypeRef::Intersection(parts) = ty else {
        return None;
    };
    match parts.as_slice() {
        [object, TsTypeRef::Pick {
            object: picked,
            keys,
        }]
        | [TsTypeRef::Pick {
            object: picked,
            keys,
        }, object]
            if object == picked.as_ref() =>
        {
            Some((object, keys))
        }
        _ => None,
    }
}

// Evaluate the selected input key only if another input cannot map to it.
pub(super) fn filters_keys(ty: &TsTypeRef, key: &str) -> bool {
    match ty {
        TsTypeRef::Named(name) => name == key,
        TsTypeRef::Never => true,
        TsTypeRef::Conditional(test) => {
            !test.inferred_names().iter().any(|name| name == key)
                && filters_keys(&test.then_type, key)
                && filters_keys(&test.else_type, key)
        }
        _ => false,
    }
}
