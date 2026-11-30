//! Callable and conformance templates used during monomorphization.

use super::*;
use crate::terlan_typeck::CoreTupleTypeElem;

/// Every callable candidate grouped by its qualified name and arity.
#[derive(Default)]
pub(in crate::compiler::native_ir) struct CallableTemplates {
    pub(in crate::compiler::native_ir) functions: BTreeMap<(String, usize), Vec<CoreFunction>>,
    receivers: super::super::application::mutable_receivers::ReceiverTargets,
    conformances: HashMap<String, Vec<nominal_parameters::GenericConformance>>,
    nominal_types: HashMap<String, NominalTypeTemplate>,
}

#[derive(Clone, PartialEq, Eq)]
struct NominalTypeTemplate {
    owner: String,
    identity: String,
    params: Vec<String>,
    body: CoreType,
}

impl CallableTemplates {
    /// Starts a callable catalog with the application's shared receiver index.
    pub(in crate::compiler::native_ir) fn new(cores: &[CoreModule]) -> Self {
        Self {
            functions: BTreeMap::new(),
            receivers: super::super::application::mutable_receivers::receiver_targets(cores),
            conformances: collect_conformances(cores),
            nominal_types: nominal_type_templates(cores),
        }
    }

    /// Projects one checked field through a nominal generic application.
    pub(super) fn field_type(&self, ty: &CoreType, field: &str, module: &str) -> Option<CoreType> {
        self.field_type_inner(ty, field, module, &mut HashSet::new())
    }

    /// Expands one nominal alias with its concrete generic arguments.
    pub(super) fn structural_type(&self, ty: &CoreType, module: &str) -> Option<CoreType> {
        let (constructor, args) = match ty {
            CoreType::Named(name) => (name.as_str(), &[][..]),
            CoreType::Apply { constructor, args } => (constructor.as_str(), args.as_slice()),
            _ => return None,
        };
        let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
        let declaration = self.nominal_type(constructor, qualified.as_deref())?;
        if declaration.params.len() != args.len() {
            return None;
        }
        let values = declaration
            .params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        Some(substitute(&declaration.body, &declaration.params, &values))
    }

    /// Infers the declared structural layout of an implicit alias constructor.
    pub(super) fn structural_constructor_type(
        &self,
        constructor: &str,
        argument_types: &[CoreType],
        module: &str,
    ) -> Option<CoreType> {
        let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
        let declaration = self.nominal_type(constructor, qualified.as_deref())?;
        let body = self.expand_nominal_types(
            &declaration.body,
            &declaration.owner,
            &mut HashSet::from([declaration.identity.clone()]),
        );
        if !matches!(body, CoreType::Tuple(_) | CoreType::Union(_)) {
            return None;
        }
        let tag = constructor.rsplit('.').next()?;
        let mut elements = Vec::with_capacity(argument_types.len() + 1);
        elements.push(CoreTupleTypeElem::Type(CoreType::AtomLiteral(
            crate::terlan_syntax::type_name_to_atom_payload(tag),
        )));
        elements.extend(argument_types.iter().cloned().map(CoreTupleTypeElem::Type));
        let actual = CoreType::Tuple(elements);
        let mut values = HashMap::new();
        unify(&body, &actual, &declaration.params, &mut values).ok()?;
        declaration
            .params
            .iter()
            .all(|parameter| values.contains_key(parameter))
            .then(|| substitute(&body, &declaration.params, &values))
    }

    fn expand_nominal_types(
        &self,
        ty: &CoreType,
        module: &str,
        active: &mut HashSet<String>,
    ) -> CoreType {
        match ty {
            CoreType::Named(constructor) => self
                .expand_nominal_reference(constructor, &[], module, active)
                .unwrap_or_else(|| ty.clone()),
            CoreType::Apply { constructor, args } => {
                let args = args
                    .iter()
                    .map(|arg| self.expand_nominal_types(arg, module, active))
                    .collect::<Vec<_>>();
                self.expand_nominal_reference(constructor, &args, module, active)
                    .unwrap_or_else(|| CoreType::Apply {
                        constructor: constructor.clone(),
                        args,
                    })
            }
            CoreType::List(element) => {
                CoreType::List(Box::new(self.expand_nominal_types(element, module, active)))
            }
            CoreType::Tuple(elements) => CoreType::Tuple(
                elements
                    .iter()
                    .map(|element| match element {
                        CoreTupleTypeElem::Type(ty) => {
                            CoreTupleTypeElem::Type(self.expand_nominal_types(ty, module, active))
                        }
                        CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                            name: name.clone(),
                            ty: self.expand_nominal_types(ty, module, active),
                        },
                    })
                    .collect(),
            ),
            CoreType::Struct { name, fields } => CoreType::Struct {
                name: name.clone(),
                fields: fields
                    .iter()
                    .map(|field| {
                        let mut field = field.clone();
                        field.ty = self.expand_nominal_types(&field.ty, module, active);
                        field
                    })
                    .collect(),
            },
            CoreType::Map(fields) => CoreType::Map(
                fields
                    .iter()
                    .map(|field| {
                        let mut field = field.clone();
                        field.value = self.expand_nominal_types(&field.value, module, active);
                        field
                    })
                    .collect(),
            ),
            CoreType::Arrow {
                params,
                return_type,
            } => CoreType::Arrow {
                params: params
                    .iter()
                    .map(|param| self.expand_nominal_types(param, module, active))
                    .collect(),
                return_type: Box::new(self.expand_nominal_types(return_type, module, active)),
            },
            CoreType::Union(variants) => CoreType::Union(
                variants
                    .iter()
                    .map(|variant| self.expand_nominal_types(variant, module, active))
                    .collect(),
            ),
            _ => ty.clone(),
        }
    }

    fn expand_nominal_reference(
        &self,
        constructor: &str,
        args: &[CoreType],
        module: &str,
        active: &mut HashSet<String>,
    ) -> Option<CoreType> {
        let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
        let declaration = self.nominal_type(constructor, qualified.as_deref())?;
        if declaration.params.len() != args.len() || !active.insert(declaration.identity.clone()) {
            return None;
        }
        let values = declaration
            .params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        let body = substitute(&declaration.body, &declaration.params, &values);
        let expanded = self.expand_nominal_types(&body, &declaration.owner, active);
        active.remove(&declaration.identity);
        Some(expanded)
    }

    /// Resolves a nominal type after generic functions move into a consumer
    /// module during application specialization.
    fn nominal_type(
        &self,
        constructor: &str,
        qualified: Option<&str>,
    ) -> Option<&NominalTypeTemplate> {
        if let Some(found) = qualified
            .and_then(|identity| self.nominal_types.get(identity))
            .or_else(|| self.nominal_types.get(constructor))
        {
            return Some(found);
        }
        let suffix = format!(".{constructor}");
        let mut matches = self
            .nominal_types
            .iter()
            .filter(|(name, _)| name.ends_with(&suffix))
            .map(|(_, template)| template);
        let first = matches.next()?;
        matches.all(|candidate| candidate == first).then_some(first)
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
        let identity = match ty {
            CoreType::Named(name) => name.as_str(),
            CoreType::Apply { constructor, .. } => constructor.as_str(),
            _ => return None,
        };
        if !active.insert(identity.to_string()) {
            return None;
        }
        let body = self.structural_type(ty, module)?;
        let projected = self.field_type_inner(&body, field, module, active);
        active.remove(identity);
        projected
    }

    pub(super) fn receiver_callable(
        &self,
        method: &str,
        arity: usize,
        receiver: &CoreType,
        caller: &str,
    ) -> Option<String> {
        super::super::application::mutable_receivers::receiver_callable(
            &self.receivers,
            method,
            arity,
            receiver,
            caller,
        )
    }

    pub(super) fn refine_generic_bounds(
        &self,
        template: &CoreFunction,
        substitution: &mut HashMap<String, CoreType>,
    ) {
        for bound in &template.generic_bounds {
            let CoreType::Apply { constructor, .. } = bound else {
                continue;
            };
            let Some(candidates) = self
                .conformances
                .get(constructor)
                .or_else(|| self.conformances.get(constructor.rsplit('.').next()?))
            else {
                continue;
            };
            let required = substitute(bound, &template.generic_params, substitution);
            let unresolved = template
                .generic_params
                .iter()
                .filter(|parameter| !substitution.contains_key(*parameter))
                .cloned()
                .map(|parameter| (parameter, CoreType::Never))
                .collect::<HashMap<_, _>>();
            let candidate_required = substitute(&required, &template.generic_params, &unresolved);
            let mut refinements = Vec::new();
            for candidate in candidates {
                let instantiated = if candidate.generic_params.is_empty() {
                    candidate.instance.clone()
                } else {
                    let mut candidate_values = HashMap::new();
                    if unify(
                        &candidate.instance,
                        &candidate_required,
                        &candidate.generic_params,
                        &mut candidate_values,
                    )
                    .is_err()
                        || candidate.generic_params.iter().any(|parameter| {
                            candidate_values
                                .get(parameter)
                                .is_none_or(|value| value == &CoreType::Never)
                        })
                    {
                        continue;
                    }
                    substitute(
                        &candidate.instance,
                        &candidate.generic_params,
                        &candidate_values,
                    )
                };
                let mut trial = substitution.clone();
                if unify(
                    &required,
                    &instantiated,
                    &template.generic_params,
                    &mut trial,
                )
                .is_ok()
                    && !refinements.iter().any(|existing| existing == &trial)
                {
                    refinements.push(trial);
                }
            }
            if let [refinement] = refinements.as_slice() {
                *substitution = refinement.clone();
            }
        }
    }
}

fn nominal_type_templates(cores: &[CoreModule]) -> HashMap<String, NominalTypeTemplate> {
    let mut templates = HashMap::new();
    for core in cores {
        for declaration in &core.types {
            let Some(body) = &declaration.core_body else {
                continue;
            };
            let template = NominalTypeTemplate {
                owner: core.module.clone(),
                identity: format!("{}.{}", core.module, declaration.name),
                params: declaration.params.clone(),
                body: body.clone(),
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

#[cfg(test)]
#[path = "templates_test.rs"]
mod tests;
