//! Preserve declared nominal identities while expanding checked patterns and projections.

use super::*;

impl CallableTemplates {
    /// Reject unknown, partial and instantiated generic layouts even when
    /// they have the same field names as a concrete declaration.
    pub(in crate::compiler::native_ir::generic_specialization) fn is_declared_struct(
        &self,
        name: &str,
        fields: &[crate::terlan_typeck::CoreStructTypeField],
    ) -> bool {
        self.nominal_types.get(name).is_some_and(|template| {
            template.params.is_empty()
                && matches!(&template.body, CoreType::Struct { name: owner, fields: declared }
                    if owner == name && declared.as_ref() == fields)
        })
    }

    /// Expands transparent nominal applications for checked pattern binding.
    pub(in crate::compiler::native_ir::generic_specialization) fn pattern_type(
        &self,
        ty: &CoreType,
        module: &str,
    ) -> CoreType {
        self.pattern_type_inner(ty, module, &mut HashSet::new(), false)
    }

    /// Expose alias and constructor shapes without replacing applied records
    /// inside bound values. Layout fields cannot recover phantom arguments.
    pub(in crate::compiler::native_ir::generic_specialization) fn binding_type(
        &self,
        ty: &CoreType,
        module: &str,
    ) -> CoreType {
        self.pattern_type_inner(ty, module, &mut HashSet::new(), true)
    }

    /// Restores a generic struct constructor's nominal result after checked
    /// transparent-layout expansion. Native specialization needs the applied
    /// type arguments for later receiver and trait dispatch; the expanded
    /// fields remain available through `nominal_types` when layout is needed.
    pub(in crate::compiler::native_ir::generic_specialization) fn nominal_constructor_result(
        &self,
        constructor: &str,
        inferred: CoreType,
        module: &str,
    ) -> CoreType {
        if matches!(inferred, CoreType::Apply { .. }) {
            return inferred;
        }
        let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
        let identity = qualified.as_deref().unwrap_or(constructor);
        let Some(template) = self
            .nominal_types
            .get(identity)
            .or_else(|| self.nominal_types.get(constructor))
            .filter(|template| {
                !template.params.is_empty() && matches!(template.body, CoreType::Struct { .. })
            })
        else {
            return inferred;
        };
        let (
            CoreType::Struct {
                fields: declared, ..
            },
            CoreType::Struct { fields: actual, .. },
        ) = (&template.body, &inferred)
        else {
            return inferred;
        };
        if declared.len() != actual.len() {
            return inferred;
        }
        let mut values = HashMap::new();
        for field in declared.iter() {
            let Some(actual) = actual.iter().find(|candidate| candidate.name == field.name) else {
                return inferred;
            };
            if super::super::generic_unification::unify(
                &field.ty,
                &actual.ty,
                &template.params,
                &mut values,
            )
            .is_err()
            {
                return inferred;
            }
        }
        let Some(args) = template
            .params
            .iter()
            .map(|parameter| values.get(parameter).cloned())
            .collect::<Option<Vec<_>>>()
        else {
            return inferred;
        };
        CoreType::Apply {
            constructor: identity.to_string(),
            // A field may bind a parameter to another expanded record. Preserve
            // its arguments before the managed ABI erases its field layout.
            args: args
                .into_iter()
                .map(|arg| self.nominal_inferred_type(arg, module))
                .collect(),
        }
    }

    /// Restores an expanded generic nominal value before callable unification.
    pub(in crate::compiler::native_ir::generic_specialization) fn nominal_inferred_type(
        &self,
        inferred: CoreType,
        module: &str,
    ) -> CoreType {
        match inferred {
            CoreType::Struct { ref name, .. } => {
                let constructor = name.clone();
                self.nominal_constructor_result(&constructor, inferred, module)
            }
            CoreType::Apply { constructor, args } => CoreType::Apply {
                constructor,
                args: args
                    .into_iter()
                    .map(|arg| self.nominal_inferred_type(arg, module))
                    .collect(),
            },
            CoreType::List(element) => {
                CoreType::List(Box::new(self.nominal_inferred_type(*element, module)))
            }
            CoreType::Tuple(elements) => CoreType::Tuple(
                elements
                    .into_iter()
                    .map(|element| match element {
                        CoreTupleTypeElem::Type(ty) => {
                            CoreTupleTypeElem::Type(self.nominal_inferred_type(ty, module))
                        }
                        CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                            name,
                            ty: self.nominal_inferred_type(ty, module),
                        },
                    })
                    .collect(),
            ),
            CoreType::Union(arms) => CoreType::Union(
                arms.into_iter()
                    .map(|arm| self.nominal_inferred_type(arm, module))
                    .collect(),
            ),
            other => other,
        }
    }

    fn pattern_type_inner(
        &self,
        ty: &CoreType,
        module: &str,
        active: &mut HashSet<String>,
        preserve_records: bool,
    ) -> CoreType {
        let nominal = match ty {
            CoreType::Named(name) => Some((name.as_str(), &[][..])),
            CoreType::Apply { constructor, args } => Some((constructor.as_str(), args.as_slice())),
            _ => None,
        };
        if let Some((constructor, args)) = nominal {
            let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
            let identity = qualified.as_deref().unwrap_or(constructor);
            if let Some(template) = self
                .nominal_types
                .get(identity)
                .or_else(|| self.nominal_types.get(constructor))
                .filter(|template| template.transparent && template.params.len() == args.len())
            {
                if preserve_records
                    && !args.is_empty()
                    && matches!(template.body, CoreType::Struct { .. })
                {
                    return ty.clone();
                }
                if active.insert(identity.to_string()) {
                    let values = template
                        .params
                        .iter()
                        .cloned()
                        .zip(args.iter().map(|arg| {
                            self.pattern_type_inner(arg, module, active, preserve_records)
                        }))
                        .collect();
                    let body = substitute(&template.body, &template.params, &values);
                    let expanded =
                        self.pattern_type_inner(&body, &template.module, active, preserve_records);
                    active.remove(identity);
                    return expanded;
                }
            }
        }
        match ty {
            CoreType::Apply { constructor, args } => CoreType::Apply {
                constructor: constructor.clone(),
                args: args
                    .iter()
                    .map(|arg| self.pattern_type_inner(arg, module, active, preserve_records))
                    .collect(),
            },
            CoreType::List(element) => CoreType::List(Box::new(self.pattern_type_inner(
                element,
                module,
                active,
                preserve_records,
            ))),
            CoreType::Tuple(elements) => CoreType::Tuple(
                elements
                    .iter()
                    .map(|element| match element {
                        CoreTupleTypeElem::Type(ty) => CoreTupleTypeElem::Type(
                            self.pattern_type_inner(ty, module, active, preserve_records),
                        ),
                        CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                            name: name.clone(),
                            ty: self.pattern_type_inner(ty, module, active, preserve_records),
                        },
                    })
                    .collect(),
            ),
            CoreType::Union(items) => CoreType::Union(
                items
                    .iter()
                    .map(|item| self.pattern_type_inner(item, module, active, preserve_records))
                    .collect(),
            ),
            _ => ty.clone(),
        }
    }

    /// Projects one checked field through a nominal generic application.
    pub(in crate::compiler::native_ir::generic_specialization) fn field_type(
        &self,
        ty: &CoreType,
        field: &str,
        module: &str,
    ) -> Option<CoreType> {
        self.field_type_inner(ty, field, module, &mut HashSet::new())
    }

    fn field_type_inner(
        &self,
        ty: &CoreType,
        field: &str,
        module: &str,
        active: &mut HashSet<String>,
    ) -> Option<CoreType> {
        if let Some(field_type) = structural_field_type(ty, field) {
            return Some(field_type.clone());
        }
        let (constructor, args) = match ty {
            CoreType::Named(name) => (name.as_str(), &[][..]),
            CoreType::Apply { constructor, args } => (constructor.as_str(), args.as_slice()),
            _ => return None,
        };
        let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
        let identity = qualified.as_deref().unwrap_or(constructor);
        let declaration = self
            .nominal_types
            .get(identity)
            .or_else(|| self.nominal_types.get(constructor))?;
        if declaration.params.len() != args.len() || !active.insert(identity.to_string()) {
            return None;
        }
        let values = declaration
            .params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        let body = substitute(&declaration.body, &declaration.params, &values);
        let projected = self.field_type_inner(&body, field, module, active);
        active.remove(identity);
        projected
    }
}

pub(super) fn nominal_type_templates(cores: &[CoreModule]) -> HashMap<String, NominalTypeTemplate> {
    let mut templates = HashMap::new();
    for core in cores {
        for declaration in &core.types {
            let Some(body) = &declaration.core_body else {
                continue;
            };
            let template = NominalTypeTemplate {
                module: core.module.clone(),
                params: declaration.parameter_names(),
                body: body.clone(),
                transparent: declaration.visibility != crate::terlan_typeck::CoreVisibility::Opaque,
            };
            templates.insert(
                format!("{}.{}", core.module, declaration.name),
                template.clone(),
            );
            templates.insert(
                crate::terlan_hir::public_type_path(&core.module, &declaration.name),
                template,
            );
        }
    }
    templates
}

fn structural_field_type<'a>(ty: &'a CoreType, name: &str) -> Option<&'a CoreType> {
    match ty {
        CoreType::Tuple(elements) => elements.iter().find_map(|element| match element {
            crate::terlan_typeck::CoreTupleTypeElem::Field { name: field, ty } if field == name => {
                Some(ty)
            }
            _ => None,
        }),
        CoreType::Struct { fields, .. } => fields
            .iter()
            .find(|candidate| candidate.name == name)
            .map(|candidate| &candidate.ty),
        CoreType::Map(fields) => fields
            .iter()
            .find(|candidate| candidate.key == name)
            .map(|candidate| &candidate.value),
        _ => None,
    }
}
