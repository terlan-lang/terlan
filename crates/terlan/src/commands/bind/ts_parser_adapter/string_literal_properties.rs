//! Names exact string alternatives at host binding boundaries.

use std::collections::{BTreeMap, BTreeSet};

use super::graph_types::join;
use super::{
    TsDeclaration, TsInterfaceMember, TsMethodDeclaration, TsTypeAliasDeclaration, TsTypeRef,
};
use crate::commands::bind::ts_dom_module_mapping::terlan_type_name;
use crate::commands::bind::ts_type_mapping::{TsPrimitiveType, TsRecordField};
use crate::terlan_hir::source_name_to_terlan_identifier;

pub(super) fn project(declarations: &mut Vec<TsDeclaration>, root: &str) {
    let namespace = join(root, "literals");
    let alias_parameters: BTreeMap<_, _> = declarations
        .iter()
        .filter_map(|declaration| match declaration {
            TsDeclaration::TypeAlias(alias) if !alias.imported => Some((
                join(&alias.namespace, &terlan_type_name(&alias.name)),
                alias.type_params.clone(),
            )),
            _ => None,
        })
        .collect();
    let occupied = declarations
        .iter()
        .filter_map(|declaration| {
            let (owner, name) = match declaration {
                TsDeclaration::Interface(value) => (&value.namespace, &value.name),
                TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
                TsDeclaration::Unsupported(_) => return None,
            };
            (owner == &namespace).then(|| terlan_type_name(name))
        })
        .collect();
    let mut projector = Projector {
        namespace,
        named: known_types(declarations),
        literal_aliases: string_aliases(declarations).collect(),
        occupied,
        fields: BTreeMap::new(),
        templates: declarations
            .iter()
            .filter_map(|declaration| {
                let TsDeclaration::TypeAlias(alias) = declaration else {
                    return None;
                };
                if alias.imported || !alias.type_params.is_empty() {
                    return None;
                }
                Some((
                    alias.ty.string_templates()?,
                    join(&alias.namespace, &terlan_type_name(&alias.name)),
                ))
            })
            .collect(),
        aliases: Vec::new(),
    };
    for declaration in declarations.iter_mut() {
        match declaration {
            TsDeclaration::Interface(interface) => {
                let owner = join(&interface.namespace, &interface.name);
                for member in &mut interface.members {
                    match member {
                        TsInterfaceMember::Property(property) => {
                            let doc = property.doc.as_deref();
                            if !projector.mixed_literals(
                                &owner,
                                &interface.name,
                                &property.name,
                                &mut property.ty,
                                doc,
                            ) {
                                projector.field(
                                    &owner,
                                    &interface.name,
                                    &property.name,
                                    &mut property.ty,
                                    doc,
                                );
                            }
                        }
                        TsInterfaceMember::Method(method) => {
                            projector.fixed_result(&owner, &interface.name, method);
                            let method_owner =
                                format!("{}{}", interface.name, terlan_type_name(&method.name));
                            for parameter in &mut method.params {
                                let (TsTypeRef::Callback { params, .. }
                                | TsTypeRef::MethodCallback { params, .. }) = &mut parameter.ty
                                else {
                                    continue;
                                };
                                for (index, argument) in params.iter_mut().enumerate() {
                                    projector.field(
                                        &owner,
                                        &method_owner,
                                        &format!("{}_argument_{}", parameter.name, index + 1),
                                        argument,
                                        None,
                                    );
                                }
                            }
                        }
                        TsInterfaceMember::Unsupported(_) => {}
                    }
                }
            }
            TsDeclaration::TypeAlias(alias) => {
                let owner = join(&alias.namespace, &alias.name);
                for method in &mut alias.indexed_methods {
                    projector.fixed_result(&owner, &alias.name, method);
                }
                projector.closed_alias_arguments(alias, &alias_parameters);
                projector.union_fields(alias);
                if !alias.imported && !alias.dependent_record {
                    let owner = join(&alias.namespace, &alias.name);
                    match &mut alias.ty {
                        TsTypeRef::Callback {
                            params,
                            return_type,
                        }
                        | TsTypeRef::MethodCallback {
                            params,
                            return_type,
                        } if alias.method_query.is_none()
                            && (alias.type_params.is_empty()
                                || matches!(params.as_slice(), [TsTypeRef::Conditional(_)])) =>
                        {
                            projector.input(&owner, &alias.name, "result", return_type);
                        }
                        ty if alias.type_params.is_empty() => {
                            projector.mixed_literals(
                                &owner,
                                &alias.name,
                                "value",
                                ty,
                                alias.doc.as_deref(),
                            );
                        }
                        _ => {}
                    }
                }
                if alias.dependent_record {
                    if let Some(fields) = &mut alias.specialized_record_fields {
                        let owner = join(&alias.namespace, &alias.name);
                        for field in fields {
                            projector.input(&owner, &alias.name, &field.name, &mut field.ty);
                        }
                    }
                }
                if let Some(query) = &mut alias.method_query {
                    let owner = join(&alias.namespace, &alias.name);
                    for parameter in &mut query.method.params {
                        projector.field(
                            &owner,
                            &alias.name,
                            &parameter.name,
                            &mut parameter.ty,
                            None,
                        );
                    }
                    alias.ty = query.callback_type();
                }
            }
            TsDeclaration::Unsupported(_) => {}
        }
    }
    declarations.extend(projector.aliases);
}

struct Projector {
    namespace: String,
    named: BTreeMap<Vec<String>, String>,
    literal_aliases: BTreeMap<String, Vec<String>>,
    occupied: BTreeSet<String>,
    fields: BTreeMap<(String, String, Vec<String>), String>,
    templates: BTreeMap<Vec<Vec<String>>, String>,
    aliases: Vec<TsDeclaration>,
}

impl Projector {
    fn fixed_result(&mut self, owner: &str, owner_name: &str, method: &mut TsMethodDeclaration) {
        if let Some(key) = &method.fixed_key {
            self.field(
                owner,
                &format!("{owner_name}{}", terlan_type_name(&method.name)),
                key,
                &mut method.return_type,
                None,
            );
        }
    }

    fn mixed_literals(
        &mut self,
        owner: &str,
        owner_name: &str,
        field: &str,
        ty: &mut TsTypeRef,
        doc: Option<&str>,
    ) -> bool {
        let TsTypeRef::Union(arms) = ty else {
            return false;
        };
        // Keep structural discriminants and type-level operations available to
        // the constructor mapper. This only names a set of direct JS strings.
        if !arms.iter().all(|arm| {
            matches!(
                arm,
                TsTypeRef::StringLiteral(_)
                    | TsTypeRef::BooleanLiteral(_)
                    | TsTypeRef::NumberLiteral(_)
                    | TsTypeRef::Primitive(_)
                    | TsTypeRef::Named(_)
                    | TsTypeRef::Null
                    | TsTypeRef::Undefined
            )
        }) {
            return false;
        }
        let (strings, mut other): (Vec<_>, Vec<_>) = arms
            .iter()
            .cloned()
            .partition(|arm| matches!(arm, TsTypeRef::StringLiteral(_)));
        if strings.is_empty()
            || other
                .iter()
                .all(|arm| matches!(arm, TsTypeRef::Null | TsTypeRef::Undefined))
        {
            return false;
        }
        if !other.contains(&TsTypeRef::Primitive(TsPrimitiveType::String)) {
            let mut domain = TsTypeRef::Union(strings);
            if literal_alternatives(&domain).is_none() {
                return false;
            }
            self.field(owner, owner_name, field, &mut domain, doc);
            other.push(domain);
        }
        *ty = super::conditional_types::union(other);
        true
    }

    fn closed_alias_arguments(
        &mut self,
        alias: &mut TsTypeAliasDeclaration,
        alias_parameters: &BTreeMap<String, Vec<String>>,
    ) {
        if alias.imported || !alias.type_params.is_empty() {
            return;
        }
        let TsTypeRef::Generic { name, args } = &mut alias.ty else {
            return;
        };
        let Some(parameters) = alias_parameters.get(name) else {
            return;
        };
        let owner = join(&alias.namespace, &alias.name);
        for (parameter, argument) in parameters.iter().zip(args) {
            if argument.string_literals().is_some() {
                let name = parameter
                    .strip_prefix('T')
                    .filter(|name| name.starts_with(char::is_uppercase))
                    .unwrap_or(parameter);
                self.field(&owner, &alias.name, name, argument, None);
            }
        }
    }

    fn input(&mut self, owner: &str, owner_name: &str, field: &str, ty: &mut TsTypeRef) {
        if self.template_field(owner_name, field, ty, None) {
            return;
        }
        if literal_alternatives(ty).is_some() {
            self.field(owner, owner_name, field, ty, None);
            return;
        }
        match ty {
            TsTypeRef::Union(arms) => {
                let mut literals = Vec::new();
                arms.retain(|arm| {
                    if matches!(arm, TsTypeRef::StringLiteral(_)) {
                        literals.push(arm.clone());
                        false
                    } else {
                        true
                    }
                });
                for arm in arms.iter_mut() {
                    self.input(owner, owner_name, field, arm);
                }
                if !literals.is_empty() {
                    let mut domain = super::conditional_types::union(literals);
                    self.field(owner, owner_name, field, &mut domain, None);
                    arms.push(domain);
                }
            }
            TsTypeRef::Record(fields)
            | TsTypeRef::ProjectedRecord(fields)
            | TsTypeRef::HostRecord(fields) => {
                for member in fields {
                    self.input(
                        owner,
                        owner_name,
                        &format!("{field}_{}", member.name),
                        &mut member.ty,
                    );
                }
            }
            _ => ty.for_each_child_mut(|child| self.input(owner, owner_name, field, child)),
        }
    }

    fn union_fields(&mut self, alias: &mut TsTypeAliasDeclaration) {
        if alias.imported || (!alias.dependent_record && alias.checked_record_bounds().is_none()) {
            return;
        }
        let ty = alias.closed_record_union.as_mut().unwrap_or(&mut alias.ty);
        let discriminator = ty.record_constructor_discriminant().map(str::to_owned);
        if discriminator.is_none() && ty.record_presence_discriminant().is_none() {
            return;
        }
        let owner = join(&alias.namespace, &alias.name);
        let TsTypeRef::Union(arms) = ty else {
            unreachable!("the constructor discriminator requires a record union");
        };
        let mut getters = common_fields(arms);
        if let Some(discriminator) = discriminator {
            for arm in arms {
                let (TsTypeRef::Record(fields) | TsTypeRef::ProjectedRecord(fields)) = arm else {
                    unreachable!("the constructor discriminator requires record arms");
                };
                for field in fields.iter_mut().filter(|field| !field.private_symbol) {
                    if field.name != discriminator && matches!(field.ty, TsTypeRef::Union(_)) {
                        self.field(&owner, &alias.name, &field.name, &mut field.ty, None);
                    }
                }
            }
            for field in &mut getters {
                self.expand_string_aliases(&mut field.ty);
                self.field(&owner, &alias.name, &field.name, &mut field.ty, None);
            }
        } else {
            // Preserve the exact present-value literals for the constructors.
            for field in &mut getters {
                self.input(&owner, &alias.name, &field.name, &mut field.ty);
            }
        }
        alias.record_getters.extend(getters);
    }

    fn expand_string_aliases(&self, ty: &mut TsTypeRef) {
        let TsTypeRef::Union(arms) = ty else {
            return;
        };
        if !arms
            .iter()
            .any(|arm| matches!(arm, TsTypeRef::StringLiteral(_)))
            || !arms.iter().any(|arm| matches!(arm, TsTypeRef::Named(_)))
        {
            return;
        }
        let mut expanded = Vec::new();
        for arm in arms {
            match arm {
                TsTypeRef::Named(name) => {
                    let Some(values) = self.literal_aliases.get(name) else {
                        return;
                    };
                    expanded.extend(values.iter().cloned().map(TsTypeRef::StringLiteral));
                }
                TsTypeRef::StringLiteral(_) | TsTypeRef::Null | TsTypeRef::Undefined => {
                    expanded.push(arm.clone());
                }
                _ => return,
            }
        }
        let expanded = super::conditional_types::union(expanded);
        if literal_alternatives(&expanded).is_some() {
            *ty = expanded;
        }
    }

    fn field(
        &mut self,
        owner: &str,
        owner_name: &str,
        field: &str,
        ty: &mut TsTypeRef,
        doc: Option<&str>,
    ) {
        if let TsTypeRef::ReadonlyArray(item) = ty {
            if item.string_literals().is_some() {
                self.field(owner, owner_name, field, item, doc);
                if matches!(item.as_ref(), TsTypeRef::Named(_)) {
                    *ty = TsTypeRef::Generic {
                        name: "std.js.ReadonlyArray".into(),
                        args: vec![item.as_ref().clone()],
                    };
                }
                return;
            }
        }
        let Some((values, nullish)) = literal_alternatives(ty) else {
            self.template_field(owner_name, field, ty, doc);
            return;
        };
        let key = (owner.to_owned(), field.to_owned(), values.clone());
        let path = if let Some(path) = self.fields.get(&key) {
            path.clone()
        } else {
            let name = self.field_name(owner_name, field);
            let path = join(&self.namespace, &name);
            let target = match self.named.get(&values) {
                Some(canonical) => TsTypeRef::Named(canonical.clone()),
                None => {
                    let literals = values
                        .iter()
                        .cloned()
                        .map(TsTypeRef::StringLiteral)
                        .collect();
                    self.named.insert(values, path.clone());
                    TsTypeRef::Union(literals)
                }
            };
            self.push_alias(name, target, doc);
            self.fields.insert(key, path.clone());
            path
        };
        let present = TsTypeRef::Named(path);
        *ty = if nullish.is_empty() {
            present
        } else {
            TsTypeRef::Union(std::iter::once(present).chain(nullish).collect())
        };
    }

    fn template_field(
        &mut self,
        owner: &str,
        field: &str,
        ty: &mut TsTypeRef,
        doc: Option<&str>,
    ) -> bool {
        let (domain, nullish) = match ty {
            TsTypeRef::Union(arms) => {
                let (nullish, domain): (Vec<_>, Vec<_>) = arms
                    .iter()
                    .cloned()
                    .partition(|arm| matches!(arm, TsTypeRef::Null | TsTypeRef::Undefined));
                (super::conditional_types::union(domain), nullish)
            }
            TsTypeRef::TemplateLiteral { .. } => (ty.clone(), Vec::new()),
            _ => return false,
        };
        let Some(templates) = domain.string_templates() else {
            return false;
        };
        let path = if let Some(path) = self.templates.get(&templates) {
            path.clone()
        } else {
            let name = self.field_name(owner, field);
            let path = join(&self.namespace, &name);
            self.push_alias(name, domain, doc);
            self.templates.insert(templates, path.clone());
            path
        };
        *ty = super::conditional_types::union(
            std::iter::once(TsTypeRef::Named(path))
                .chain(nullish)
                .collect(),
        );
        true
    }

    fn field_name(&mut self, owner: &str, field: &str) -> String {
        let field = source_name_to_terlan_identifier(field);
        let mut base = terlan_type_name(owner);
        base.extend(field.split('_').map(terlan_type_name));
        let name = std::iter::once(base.clone())
            .chain((2..).map(|index| format!("{base}_{index}")))
            .find(|name| {
                !self.occupied.contains(name) && !self.occupied.contains(&format!("{name}Test"))
            })
            .expect("string property modules have unbounded suffixes");
        self.occupied.extend([name.clone(), format!("{name}Test")]);
        name
    }

    fn push_alias(&mut self, name: String, ty: TsTypeRef, doc: Option<&str>) {
        self.aliases
            .push(TsDeclaration::TypeAlias(Box::new(TsTypeAliasDeclaration {
                dependent_record: false,
                query_record_constructor: false,
                specialized_record_fields: None,
                closed_record_union: None,
                open_exclusive_record: false,
                record_selection: false,
                record_fields: Vec::new(),
                record_getters: Vec::new(),
                imported: false,
                host_record: false,
                method_query: None,
                indexed_methods: Vec::new(),
                projected_properties: Vec::new(),
                type_constraints: Vec::new(),
                namespace: self.namespace.clone(),
                name,
                doc: doc.map(str::to_owned),
                record_field_docs: Default::default(),
                type_params: Vec::new(),
                type_defaults: Vec::new(),
                ty,
            })));
    }
}

fn common_fields(arms: &[TsTypeRef]) -> Vec<TsRecordField> {
    let Some(records) = arms
        .iter()
        .map(TsTypeRef::record_fields)
        .collect::<Option<Vec<_>>>()
    else {
        return Vec::new();
    };
    let Some(first) = records.first() else {
        return Vec::new();
    };
    first
        .iter()
        .filter_map(|field| {
            field.string_name()?;
            let fields = records
                .iter()
                .map(|record| record.iter().find(|candidate| candidate.same_key(field)))
                .collect::<Option<Vec<_>>>()?;
            Some(TsRecordField {
                private_symbol: false,
                name: field.name.clone(),
                optional: fields.iter().any(|field| field.optional),
                readonly: fields.iter().any(|field| field.readonly),
                ty: common_field_type(fields.into_iter().map(|field| field.ty.clone()).collect()),
            })
        })
        .collect()
}

fn common_field_type(types: Vec<TsTypeRef>) -> TsTypeRef {
    use TsTypeRef::{BooleanLiteral, Primitive, StringLiteral, Union};
    let mut arms = match super::conditional_types::union(types) {
        Union(arms) => arms,
        ty => return ty,
    };
    if arms.contains(&Primitive(TsPrimitiveType::String)) {
        arms.retain(|arm| !matches!(arm, StringLiteral(_)));
    }
    let boolean = Primitive(TsPrimitiveType::Boolean);
    if arms.contains(&boolean)
        || (arms.contains(&BooleanLiteral(true)) && arms.contains(&BooleanLiteral(false)))
    {
        arms.retain(|arm| !matches!(arm, BooleanLiteral(_)) && arm != &boolean);
        arms.push(boolean);
    }
    super::conditional_types::union(arms)
}

pub(super) fn known_types(declarations: &[TsDeclaration]) -> BTreeMap<Vec<String>, String> {
    let mut named = BTreeMap::new();
    for (name, literals) in string_aliases(declarations) {
        named
            .entry(literals)
            .and_modify(|canonical: &mut String| {
                if name < *canonical {
                    canonical.clone_from(&name);
                }
            })
            .or_insert(name);
    }
    named
}

fn string_aliases(
    declarations: &[TsDeclaration],
) -> impl Iterator<Item = (String, Vec<String>)> + '_ {
    declarations.iter().filter_map(|declaration| {
        let TsDeclaration::TypeAlias(alias) = declaration else {
            return None;
        };
        if alias.imported || !alias.type_params.is_empty() {
            return None;
        }
        Some((
            join(&alias.namespace, &terlan_type_name(&alias.name)),
            alias
                .ty
                .string_literals()?
                .into_iter()
                .map(str::to_owned)
                .collect(),
        ))
    })
}

fn literal_alternatives(ty: &TsTypeRef) -> Option<(Vec<String>, Vec<TsTypeRef>)> {
    let alternatives = match ty {
        TsTypeRef::Union(alternatives) => alternatives.as_slice(),
        _ => std::slice::from_ref(ty),
    };
    let mut names = BTreeSet::from(["as_string".to_owned()]);
    let mut values = BTreeSet::new();
    let mut nullish = Vec::new();
    for alternative in alternatives {
        match alternative {
            TsTypeRef::StringLiteral(value) => {
                if values.insert(value) && !names.insert(source_name_to_terlan_identifier(value)) {
                    return None;
                }
            }
            TsTypeRef::Null | TsTypeRef::Undefined => nullish.push(alternative.clone()),
            _ => return None,
        }
    }
    (!values.is_empty()).then(|| (values.into_iter().cloned().collect(), nullish))
}
