//! Gives closed TypeScript Record and browser Pick properties native bindings.

use super::*;

pub(super) struct Records {
    names: BTreeSet<String>,
    pub(super) declarations: Vec<TsDeclaration>,
}

impl Records {
    pub(super) fn new(declarations: &[TsDeclaration]) -> Self {
        let names = declarations
            .iter()
            .filter_map(|declaration| {
                let (namespace, name) = match declaration {
                    TsDeclaration::Interface(interface) => (&interface.namespace, &interface.name),
                    TsDeclaration::TypeAlias(alias) => (&alias.namespace, &alias.name),
                    TsDeclaration::Unsupported(_) => return None,
                };
                Some(join(namespace, &terlan_type_name(name)))
            })
            .collect();
        Self {
            names,
            declarations: Vec::new(),
        }
    }

    pub(super) fn project(
        &mut self,
        evaluator: &Evaluator,
        namespace: &str,
        owner: &str,
        owner_parameters: &[String],
        property: &mut TsPropertyDeclaration,
    ) {
        if !owner_parameters.is_empty() {
            return;
        }
        let readonly_body = super::super::readonly_objects::object(&property.ty);
        let mut active = ActiveAliases::default();
        let Some(fields) = fields(
            evaluator,
            readonly_body.unwrap_or(&property.ty),
            &mut active,
        ) else {
            return;
        };
        if fields.is_empty() {
            return;
        }
        let mut names = BTreeSet::new();
        let members = fields
            .into_iter()
            .map(|mut field| {
                let name = source_name_to_terlan_identifier(&field.name);
                if !names.insert(name) {
                    return None;
                }
                evaluator.normalize(&mut field.ty, &mut active);
                evaluator.project_js_references(&mut field.ty, &mut active);
                field.readonly |= readonly_body.is_some();
                map_ts_type_to_terlan(&field.ty).terlan_type?;
                Some(TsInterfaceMember::Property(field))
            })
            .collect::<Option<Vec<_>>>();
        let Some(members) = members else {
            return;
        };
        let namespace = join(namespace, &terlan_type_name(owner));
        let name = super::super::host_record_properties::fresh_name(
            &terlan_type_name(&property.name),
            |name| self.names.contains(&join(&namespace, name)),
        );
        let path = join(&namespace, &name);
        self.names.insert(path.clone());
        self.names.insert(join(&namespace, &format!("{name}Test")));
        self.declarations
            .push(TsDeclaration::Interface(Box::new(TsInterfaceDeclaration {
                parents: Vec::new(),
                plain_record: true,
                implicit_index_signatures: false,
                structural_record: true,
                partial_projection: None,
                constructor_object_bounds: Vec::new(),
                type_constraints: Vec::new(),
                raw_record_constructor: true,
                alias: None,
                namespace,
                name,
                doc: property.doc.clone(),
                type_params: Vec::new(),
                type_defaults: Vec::new(),
                members,
            })));
        property.ty = TsTypeRef::Named(path);
    }
}

fn fields(
    evaluator: &Evaluator,
    record: &TsTypeRef,
    active: &mut ActiveAliases,
) -> Option<Vec<TsPropertyDeclaration>> {
    match record {
        TsTypeRef::KeyedRecord { .. } => {
            let TsTypeRef::ProjectedRecord(fields) = evaluator.record_operation(record, active)?
            else {
                return None;
            };
            Some(
                fields
                    .into_iter()
                    .map(|field| TsPropertyDeclaration {
                        name: field.name,
                        computed_key: None,
                        doc: None,
                        readonly: false,
                        optional: field.optional,
                        ty: field.ty,
                    })
                    .collect(),
            )
        }
        TsTypeRef::Pick { object, keys } => {
            let TsTypeRef::Named(owner) = object.as_ref() else {
                return None;
            };
            evaluator
                .record_keys(keys, active)?
                .iter()
                .map(|key| super::super::browser_heritage::direct_property(owner, key))
                .collect()
        }
        _ => None,
    }
}
