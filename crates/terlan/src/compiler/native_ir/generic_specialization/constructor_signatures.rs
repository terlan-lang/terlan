//! Physical struct initializer signatures used by generic argument inference.

use super::*;
use crate::terlan_typeck::{CoreParam, CoreRecordExprField};

/// Infers a nominal application from checked field signatures, matching fields
/// by name rather than assuming the source literal follows declaration order.
pub(super) fn infer_record(
    name: &str,
    fields: &[CoreRecordExprField],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    let candidates = callable_templates(templates, module, name, fields.len());
    let mut records = candidates.into_iter().flatten().filter(|candidate| {
        candidate.clauses.is_empty()
            && matches!(
                candidate.core_return_type,
                Some(CoreType::Struct { .. } | CoreType::Apply { .. })
            )
    });
    let Some(record) = records.next() else {
        return Some(CoreType::Named(name.into()));
    };
    if records.next().is_some() {
        return None;
    }
    if record.generic_params.is_empty() {
        return Some(CoreType::Named(name.into()));
    }
    infer_record_application(
        &record.name,
        &record.generic_params,
        record
            .params
            .iter()
            .map(|p| (p.name.as_str(), p.core_ty.as_ref())),
        fields,
        |expr| infer_type(expr, variables, templates, module),
    )
}

/// Both receiver write-back and call specialization must retain the same
/// application, including when a literal initializes fields out of order.
pub(in crate::compiler::native_ir) fn infer_record_application<'a>(
    name: &str,
    params: &[String],
    declared: impl Iterator<Item = (&'a str, Option<&'a CoreType>)> + Clone,
    fields: &[CoreRecordExprField],
    mut infer: impl FnMut(&CoreExpr) -> Option<CoreType>,
) -> Option<CoreType> {
    let mut values = HashMap::new();
    let mut callbacks = Vec::new();
    for (key, ty) in declared.clone() {
        let mut matches = fields.iter().filter(|field| field.key == key);
        let field = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let expected = ty?;
        if let Some(actual) = infer(&field.value) {
            unify(expected, &actual, params, &mut values).ok()?;
        } else if let (
            CoreExpr::Lam { .. },
            CoreType::Arrow {
                params: inputs,
                return_type,
            },
        ) = (&field.value, expected)
        {
            callbacks.push((&field.value, inputs, return_type.as_ref()));
        } else {
            return None;
        }
    }
    // A closure may be the only initializer of its owner's type parameter.
    // Infer it from the same shared input/output position as a call argument,
    // even in packages where no overload resolution pass is needed.
    for (callback, inputs, result) in callbacks {
        if let Some(output) = callback_output(callback, inputs, result, Option::is_none, |probe| {
            infer(probe)
        }) {
            unify(result, &output, params, &mut values).ok()?;
        }
    }
    let mut args = params
        .iter()
        .map(|p| values.remove(p))
        .collect::<Option<Vec<_>>>()?;
    super::super::dynamic_return::prepare_stored_arguments(
        declared.filter_map(|(_, ty)| ty),
        params,
        &mut args,
    );
    Some(CoreType::Apply {
        constructor: name.into(),
        args,
    })
}

/// Adds checked field signatures to inference, without generating executable bodies.
pub(super) fn collect(cores: &[CoreModule], templates: &mut CallableTemplates) {
    let mut tuple_candidates = HashMap::new();
    for core in cores {
        let nominal_parameters = core
            .types
            .iter()
            .map(|declaration| (declaration.name.as_str(), declaration.parameter_names()))
            .collect::<HashMap<_, _>>();
        let union_variant_names = core
            .types
            .iter()
            .filter_map(|declaration| match declaration.core_body.as_ref()? {
                CoreType::Union(variants) => Some(variants),
                _ => None,
            })
            .flatten()
            .filter_map(|variant| match variant {
                CoreType::Named(name) => Some(name),
                CoreType::Apply { constructor, .. } => Some(constructor),
                _ => None,
            })
            .filter_map(|identity| identity.rsplit('.').next())
            .collect::<HashSet<_>>();
        for declaration in &core.constructors {
            let Some(declared_parameters) = nominal_parameters.get(declaration.name.as_str())
            else {
                continue;
            };
            if union_variant_names.contains(declaration.name.as_str()) {
                continue;
            }
            if core.types.iter().any(|ty| {
                ty.name == declaration.name && matches!(ty.core_body, Some(CoreType::Struct { .. }))
            }) {
                continue;
            }
            let Some(result) = declaration.core_return_type.clone() else {
                continue;
            };
            if declaration.vararg.is_some() || declaration.params.len() != declaration.min_arity {
                continue;
            }
            let name = format!("{}.{}", core.module, declaration.name);
            let mut generic_params = declaration
                .implementation
                .as_ref()
                .map(|implementation| implementation.generic_params.clone())
                .filter(|parameters| !parameters.is_empty())
                .unwrap_or_else(|| declared_parameters.clone());
            if generic_params.is_empty() {
                let mut inferred = HashSet::new();
                for ty in declaration
                    .params
                    .iter()
                    .filter_map(|parameter| parameter.core_ty.as_ref())
                    .chain(std::iter::once(&result))
                {
                    collect_implicit_generic_params(ty, &mut inferred);
                }
                generic_params = inferred.into_iter().collect();
                generic_params.sort();
            }
            templates
                .functions
                .entry((name.clone(), declaration.params.len()))
                .or_default()
                .push(CoreFunction {
                    name,
                    source: None,
                    receiver_method: false,
                    receiver_mutable: false,
                    receiver_command: false,
                    trait_method: None,
                    arity: declaration.params.len(),
                    public: declaration.public,
                    generic_params,
                    generic_bounds: Vec::new(),
                    native_operation: None,
                    params: declaration.params.clone(),
                    return_type: result.contract_text(),
                    core_return_type: Some(result),
                    clauses: Vec::new(),
                });
        }
        for declaration in &core.types {
            if union_variant_names.contains(declaration.name.as_str()) {
                continue;
            }
            let resolved_body = declaration
                .core_body
                .as_ref()
                .filter(|body| {
                    templates.may_form_tagged_tuple(body, &core.module, &mut tuple_candidates)
                })
                .map(|body| templates.pattern_type(body, &core.module));
            if let Some(fields) = resolved_body
                .as_ref()
                .and_then(transparent_alias_constructor_fields)
            {
                let name = format!("{}.{}", core.module, declaration.name);
                let generic_params = declaration.parameter_names();
                let result = resolved_body.expect("tagged alias constructor has a body");
                let arity = fields.len();
                let explicit = core.constructors.iter().any(|constructor| {
                    constructor.name == declaration.name
                        && constructor.params.len() == arity
                        && constructor.implementation.is_some()
                });
                let synthesized = vec![CoreFunction {
                    name,
                    source: None,
                    receiver_method: false,
                    receiver_mutable: false,
                    receiver_command: false,
                    trait_method: None,
                    arity: fields.len(),
                    public: false,
                    generic_params,
                    generic_bounds: Vec::new(),
                    native_operation: None,
                    params: fields,
                    return_type: result.contract_text(),
                    core_return_type: Some(result),
                    clauses: Vec::new(),
                }];
                let entry = templates
                    .functions
                    .entry((format!("{}.{}", core.module, declaration.name), arity));
                if explicit {
                    entry.or_insert(synthesized);
                } else {
                    match entry {
                        std::collections::btree_map::Entry::Occupied(mut entry) => {
                            entry.insert(synthesized);
                        }
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            entry.insert(synthesized);
                        }
                    }
                }
                continue;
            }
            let Some(result @ CoreType::Struct { fields, .. }) = &declaration.core_body else {
                continue;
            };
            let name = format!("{}.{}", core.module, declaration.name);
            let generic_params = declaration.parameter_names();
            let nominal_result = if generic_params.is_empty() {
                result.clone()
            } else {
                CoreType::Apply {
                    constructor: name.clone(),
                    args: generic_params
                        .iter()
                        .cloned()
                        .map(CoreType::Named)
                        .collect(),
                }
            };
            templates.functions.insert(
                (name.clone(), fields.len()),
                vec![CoreFunction {
                    name,
                    source: None,
                    receiver_method: false,
                    receiver_mutable: false,
                    receiver_command: false,
                    trait_method: None,
                    arity: fields.len(),
                    public: false,
                    generic_params,
                    generic_bounds: Vec::new(),
                    native_operation: None,
                    params: fields
                        .iter()
                        .map(|field| CoreParam {
                            name: field.name.clone(),
                            ty: field.ty.contract_text(),
                            core_ty: Some(field.ty.clone()),
                        })
                        .collect(),
                    return_type: nominal_result.contract_text(),
                    core_return_type: Some(nominal_result),
                    clauses: Vec::new(),
                }],
            );
        }
    }
}

/// Recovers the user-visible parameters of an implicit tagged-alias
/// constructor. The leading atom is the runtime tag, not a source argument.
fn transparent_alias_constructor_fields(body: &CoreType) -> Option<Vec<CoreParam>> {
    let CoreType::Tuple(elements) = body else {
        return None;
    };
    matches!(
        elements.first(),
        Some(CoreTupleTypeElem::Type(CoreType::AtomLiteral(_)))
            | Some(CoreTupleTypeElem::Field {
                ty: CoreType::AtomLiteral(_),
                ..
            })
    )
    .then_some(())?;
    elements
        .iter()
        .skip(1)
        .enumerate()
        .map(|(index, element)| {
            let (name, ty) = match element {
                CoreTupleTypeElem::Type(ty) => (format!("argument_{index}"), ty),
                CoreTupleTypeElem::Field { name, ty } => (name.clone(), ty),
            };
            Some(CoreParam {
                name,
                ty: ty.contract_text(),
                core_ty: Some(ty.clone()),
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "constructor_signatures_test.rs"]
mod tests;
