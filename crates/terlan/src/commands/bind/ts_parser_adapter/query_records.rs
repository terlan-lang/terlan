//! Exposes constructors for record inputs of checked type queries.

use super::{
    has_computation, join, reference, source_name_to_terlan_identifier, terlan_type_name,
    ActiveAliases, BTreeMap, BTreeSet, Evaluator, TsDeclaration, TsRecordField,
    TsTypeAliasDeclaration, TsTypeRef,
};

impl Evaluator {
    pub(super) fn project_query_records(&self, declarations: &mut Vec<TsDeclaration>) {
        let mut inputs = QueryRecordInputs::new(declarations);
        let presence_aliases = declarations
            .iter()
            .filter_map(|declaration| {
                let TsDeclaration::TypeAlias(alias) = declaration else {
                    return None;
                };
                let ty = alias.closed_record_union.as_ref().unwrap_or(&alias.ty);
                (!alias.imported
                    && alias.type_params.is_empty()
                    && ty.record_presence_discriminant().is_some())
                .then(|| {
                    (
                        join(&alias.namespace, &terlan_type_name(&alias.name)),
                        ty.clone(),
                    )
                })
            })
            .collect::<Vec<_>>();
        let exclusive_aliases = declarations
            .iter()
            .filter_map(|declaration| {
                let TsDeclaration::TypeAlias(alias) = declaration else {
                    return None;
                };
                let records = alias.closed_record_union.as_ref()?;
                (!alias.imported && records.exclusive_record_cases().is_some()).then(|| {
                    (
                        join(&alias.namespace, &terlan_type_name(&alias.name)),
                        alias.ty.clone(),
                        records.clone(),
                    )
                })
            })
            .collect::<Vec<_>>();
        for declaration in declarations.iter_mut() {
            let TsDeclaration::TypeAlias(alias) = declaration else {
                continue;
            };
            if !alias.imported && alias.type_params.is_empty() && alias.method_query.is_none() {
                inputs.project_callback_parameters(&alias.namespace, &alias.name, &mut alias.ty);
            }
            for method in &mut alias.indexed_methods {
                let Some(key) = &method.fixed_key else {
                    continue;
                };
                for parameter in &mut method.params {
                    if !parameter.rest {
                        inputs.project(
                            &alias.namespace,
                            &alias.name,
                            &format!("{key}_{}", parameter.name),
                            &mut parameter.ty,
                        );
                    }
                }
            }
            let Some(query) = &mut alias.method_query else {
                continue;
            };
            let owner = join(&alias.namespace, &terlan_type_name(&alias.name));
            let Some(original) = self.aliases.get(&owner) else {
                continue;
            };
            let TsTypeRef::MethodQuery { args, .. } = &original.ty else {
                continue;
            };
            let rest_start = query.declared_parameters.iter().position(|p| p.rest);
            for (index, parameter) in query.method.params.iter_mut().enumerate() {
                if parameter.rest {
                    continue;
                }
                if rest_start.is_some_and(|rest| index >= rest)
                    && inputs.project(
                        &alias.namespace,
                        &alias.name,
                        &parameter.name,
                        &mut parameter.ty,
                    )
                {
                    query.method.partial = true;
                    continue;
                }
                if parameter.optional {
                    continue;
                }
                if let Some(declared) = query.declared_parameters.get(index) {
                    let mut candidates = exclusive_aliases.iter().filter(|(_, alias, records)| {
                        *alias == declared.ty && *records == parameter.ty
                    });
                    if let (Some((name, _, _)), None) = (candidates.next(), candidates.next()) {
                        parameter.ty = TsTypeRef::Named(name.clone());
                        continue;
                    }
                }
                if let Some(records) = presence_union(&parameter.ty) {
                    let mut existing = presence_aliases.iter().filter(|(_, ty)| *ty == records);
                    let reusable = existing.next().filter(|_| existing.next().is_none());
                    let path = if let Some((path, _)) = reusable {
                        path.clone()
                    } else {
                        let name = query_input_name(
                            &alias.namespace,
                            &alias.name,
                            &parameter.name,
                            &mut inputs.occupied,
                        );
                        let path = join(&alias.namespace, &name);
                        let nominal = query
                            .declared_parameters
                            .iter()
                            .find(|declared| declared.name == parameter.name)
                            .and_then(|declared| {
                                self.presence_union_source(&declared.ty, &records)
                            });
                        let mut constructor = query_input_alias(
                            &alias.namespace,
                            name,
                            nominal.clone().unwrap_or_else(|| records.clone()),
                            None,
                        );
                        constructor.closed_record_union = nominal.map(|_| records.clone());
                        inputs
                            .constructors
                            .push(TsDeclaration::TypeAlias(Box::new(constructor)));
                        path
                    };
                    replace_presence_union(&mut parameter.ty, &records, &path);
                    continue;
                }
                let parameter_atoms = match &parameter.ty {
                    TsTypeRef::Union(arms) => arms.as_slice(),
                    ty => std::slice::from_ref(ty),
                };
                let mut record_inputs = parameter_atoms.iter().filter_map(|ty| {
                    self.query_record_fields(ty, args)
                        .map(|fields| (ty.clone(), fields))
                });
                let Some((ty, fields)) = record_inputs.next() else {
                    continue;
                };
                if record_inputs.next().is_some() {
                    continue;
                }
                let name = query_input_name(
                    &alias.namespace,
                    &alias.name,
                    &parameter.name,
                    &mut inputs.occupied,
                );
                let path = join(&alias.namespace, &name);
                if parameter.ty == ty && ty.record_fields().is_some() {
                    parameter.ty = TsTypeRef::Named(path);
                    query.method.partial = true;
                }
                inputs
                    .constructors
                    .push(TsDeclaration::TypeAlias(Box::new(query_input_alias(
                        &alias.namespace,
                        name,
                        ty,
                        Some(fields),
                    ))));
            }
            alias.ty = query.callback_type();
        }
        declarations.extend(inputs.constructors);
    }

    fn presence_union_source(
        &self,
        declared: &TsTypeRef,
        records: &TsTypeRef,
    ) -> Option<TsTypeRef> {
        let alternatives = match declared {
            TsTypeRef::Union(arms) => arms.as_slice(),
            ty => std::slice::from_ref(ty),
        };
        let mut exact = alternatives.iter().filter(|alternative| {
            self.dependent_record_union(alternative).as_ref() == Some(records)
        });
        let source = exact.next()?;
        exact.next().is_none().then(|| source.clone())
    }

    fn query_record_fields(
        &self,
        ty: &TsTypeRef,
        type_arguments: &[TsTypeRef],
    ) -> Option<Vec<TsRecordField>> {
        if ty.record_fields().is_none()
            && !(matches!(ty, TsTypeRef::Generic { .. }) && self.uses_dependent_record(ty))
        {
            return None;
        }
        let active = &mut ActiveAliases::default();
        let record = self.operand(ty, active);
        let mut fields = record.record_fields()?.to_vec();
        if fields
            .iter()
            .any(|field| field.private_symbol && !field.optional)
        {
            return None;
        }
        fields.retain(|field| !field.private_symbol);
        let mut specialized_field = false;
        for field in &mut fields {
            if !field.optional {
                if let Some(input) = self.query_record_argument(&field.ty, type_arguments, active) {
                    field.ty = input;
                    specialized_field = true;
                    continue;
                }
            }
            let resolved = self.operand(&field.ty, active);
            if resolved.string_literals().is_some() {
                field.ty = resolved;
            }
            self.materialize_computed_input(&mut field.ty, active, &mut BTreeSet::new());
            self.project_js_references(&mut field.ty, active);
        }
        specialized_field.then_some(fields)
    }

    fn query_record_argument(
        &self,
        ty: &TsTypeRef,
        arguments: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        if reference(ty).is_some() && !has_computation(ty, &self.computed) {
            return None;
        }
        let shape = self.operand(ty, active);
        let fields = shape.record_fields()?;
        let required_keys = |fields: &[TsRecordField]| {
            fields
                .iter()
                .filter(|field| !field.optional)
                .filter_map(TsRecordField::string_name)
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        };
        let keys = required_keys(fields);
        if keys.is_empty() {
            return None;
        }
        let mut candidates = arguments.iter().filter(|argument| {
            let TsTypeRef::Named(name) = argument else {
                return false;
            };
            self.aliases.get(name).is_some_and(|alias| {
                alias.type_params.is_empty() && matches!(alias.ty, TsTypeRef::Record(_))
            }) && {
                let candidate = self.operand(argument, active);
                candidate
                    .record_fields()
                    .is_some_and(|input| required_keys(input) == keys)
                    && self.extends(&candidate, &shape, active) == Some(true)
            }
        });
        let candidate = candidates.next()?.clone();
        candidates.next().is_none().then_some(candidate)
    }
}

struct QueryRecordInputs {
    occupied: BTreeSet<String>,
    constructors: Vec<TsDeclaration>,
    by_namespace: BTreeMap<String, Vec<(TsTypeRef, String)>>,
}

impl QueryRecordInputs {
    fn new(declarations: &[TsDeclaration]) -> Self {
        let occupied = declarations
            .iter()
            .filter_map(|declaration| {
                let (namespace, name) = match declaration {
                    TsDeclaration::Interface(value) => (&value.namespace, &value.name),
                    TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
                    TsDeclaration::Unsupported(_) => return None,
                };
                Some(join(namespace, &terlan_type_name(name)))
            })
            .collect();
        Self {
            occupied,
            constructors: Vec::new(),
            by_namespace: BTreeMap::new(),
        }
    }

    fn project_callback_parameters(&mut self, namespace: &str, owner: &str, ty: &mut TsTypeRef) {
        let params = match ty {
            TsTypeRef::Callback { params, .. } | TsTypeRef::MethodCallback { params, .. } => params,
            _ => return,
        };
        for (index, parameter) in params.iter_mut().enumerate() {
            if parameter.record_discriminant().is_none() {
                continue;
            }
            let label = format!("argument_{}", index + 1);
            let TsTypeRef::Union(arms) = parameter else {
                unreachable!("a record discriminant belongs to a union");
            };
            for arm in arms {
                let (TsTypeRef::Record(fields) | TsTypeRef::ProjectedRecord(fields)) = arm else {
                    unreachable!("a record discriminant requires record arms");
                };
                for field in fields {
                    if super::super::readonly_objects::members(&field.ty).is_some() {
                        let field_name = format!("{label}_{}", field.name);
                        self.name_type(namespace, owner, &field_name, &mut field.ty, None);
                    }
                }
            }
            // The callback sees the same JavaScript object. Its discriminant
            // proves which typed view is available without adapting the value.
            self.name_type(namespace, owner, &label, parameter, None);
        }
    }

    /// Materialize a checked object for computed records, renamed JavaScript
    /// keys, and optional fields that need to be omitted when absent.
    fn project(
        &mut self,
        namespace: &str,
        owner: &str,
        parameter: &str,
        ty: &mut TsTypeRef,
    ) -> bool {
        let Some(fields) = ty.record_fields() else {
            return false;
        };
        let preserves_keys = matches!(ty, TsTypeRef::HostRecord(_));
        let needs_constructor = matches!(ty, TsTypeRef::ProjectedRecord(_))
            || fields.iter().any(|field| {
                field.optional
                    || (!preserves_keys
                        && field
                            .string_name()
                            .is_some_and(|name| source_name_to_terlan_identifier(name) != name))
            });
        if !needs_constructor {
            return false;
        }
        let fields = Some(fields.to_vec());
        self.name_type(namespace, owner, parameter, ty, fields);
        true
    }

    fn name_type(
        &mut self,
        namespace: &str,
        owner: &str,
        label: &str,
        ty: &mut TsTypeRef,
        fields: Option<Vec<TsRecordField>>,
    ) {
        let known = self.by_namespace.entry(namespace.into()).or_default();
        if let Some((_, path)) = known.iter().find(|(record, _)| record == ty) {
            *ty = TsTypeRef::Named(path.clone());
            return;
        }
        let name = query_input_name(namespace, owner, label, &mut self.occupied);
        let path = join(namespace, &name);
        let body = fields
            .as_ref()
            .map_or_else(|| ty.clone(), |fields| TsTypeRef::Record(fields.clone()));
        self.constructors
            .push(TsDeclaration::TypeAlias(Box::new(query_input_alias(
                namespace, name, body, fields,
            ))));
        known.push((std::mem::replace(ty, TsTypeRef::Named(path.clone())), path));
    }
}

fn query_input_name(
    namespace: &str,
    owner: &str,
    parameter: &str,
    occupied: &mut BTreeSet<String>,
) -> String {
    let suffix = source_name_to_terlan_identifier(parameter)
        .split('_')
        .map(terlan_type_name)
        .collect::<String>();
    let base = format!("{}{suffix}", terlan_type_name(owner));
    let name = std::iter::once(base.clone())
        .chain((2..).map(|suffix| format!("{base}{suffix}")))
        .find(|name| {
            let path = join(namespace, name);
            !occupied.contains(&path) && !occupied.contains(&format!("{path}Test"))
        })
        .expect("unbounded constructor suffixes");
    let path = join(namespace, &name);
    occupied.extend([path.clone(), format!("{path}Test")]);
    name
}

fn query_input_alias(
    namespace: &str,
    name: String,
    ty: TsTypeRef,
    fields: Option<Vec<TsRecordField>>,
) -> TsTypeAliasDeclaration {
    TsTypeAliasDeclaration {
        dependent_record: fields.is_some(),
        query_record_constructor: fields.is_some(),
        specialized_record_fields: fields,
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
        namespace: namespace.into(),
        name,
        doc: None,
        record_field_docs: Default::default(),
        type_params: Vec::new(),
        type_defaults: Vec::new(),
        ty,
    }
}

fn presence_union(ty: &TsTypeRef) -> Option<TsTypeRef> {
    let TsTypeRef::Union(arms) = ty else {
        return None;
    };
    let records = TsTypeRef::Union(
        arms.iter()
            .filter(|arm| arm.record_fields().is_some())
            .cloned()
            .collect(),
    );
    records.record_presence_discriminant()?;
    Some(records)
}

/// Use the same opaque type in direct arguments and factory results. Preserve
/// other arms of the union, including injectable or annotated factories.
fn replace_presence_union(ty: &mut TsTypeRef, records: &TsTypeRef, name: &str) {
    if let (TsTypeRef::Union(arms), TsTypeRef::Union(record_arms)) = (&mut *ty, records) {
        if record_arms.iter().all(|record| arms.contains(record)) {
            arms.retain(|arm| !record_arms.contains(arm));
            arms.push(TsTypeRef::Named(name.into()));
            *ty = super::union(std::mem::take(arms));
        }
    }
    ty.for_each_child_mut(|child| replace_presence_union(child, records, name));
}
