//! Retains concrete nominal struct layouts used by monomorphized applications.

use super::super::{
    dynamic_return::{prepare_nested_record_storage, prepare_record_storage},
    specialization_budget::{SpecializationBudget, SpecializationKind},
    NativeIrResult,
};
use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{
    visit_core_expr_mut, CoreExpr, CoreModule, CoreTupleTypeElem, CoreType,
};

/// Instantiates checked declarations using the same substitution as functions.
/// The application type remains nominal; each argument vector owns a distinct
/// managed identity, even when two instantiations have identical physical kinds.
pub(super) fn retain(
    cores: &mut [CoreModule],
    budget: &mut SpecializationBudget,
) -> NativeIrResult<()> {
    let templates = cores
        .iter()
        .enumerate()
        .flat_map(|(owner, core)| {
            core.types
                .iter()
                .filter(|declaration| {
                    matches!(declaration.core_body, Some(CoreType::Struct { .. }))
                        && !declaration.params.is_empty()
                })
                .map(move |declaration| {
                    (
                        format!("{}.{}", core.module, declaration.name),
                        (owner, declaration.clone()),
                    )
                })
        })
        .collect::<HashMap<_, _>>();
    if templates.is_empty() {
        return Ok(());
    }
    let mut pending = Vec::new();
    let is_template = |name: &str| templates.contains_key(name);
    for core in cores.iter_mut() {
        for function in &mut core.functions {
            for ty in function
                .params
                .iter()
                .filter_map(|parameter| parameter.core_ty.as_ref())
                .chain(function.core_return_type.iter())
            {
                collect(ty, &mut pending, &is_template);
            }
            for clause in &mut function.clauses {
                for expression in clause
                    .guard
                    .iter_mut()
                    .filter_map(|guard| guard.core_expr.as_mut())
                    .chain(clause.body.core_expr.as_mut())
                {
                    visit_core_expr_mut(expression, &mut |expr| match expr {
                        CoreExpr::Cast { target_type, .. } => {
                            collect(target_type, &mut pending, &is_template)
                        }
                        CoreExpr::Intrinsic(call) => {
                            collect(&call.return_type, &mut pending, &is_template)
                        }
                        CoreExpr::Lam {
                            parameter_types, ..
                        } => {
                            for ty in parameter_types.iter().flatten() {
                                collect(ty, &mut pending, &is_template);
                            }
                        }
                        _ => {}
                    });
                }
            }
        }
    }
    let mut seen = HashSet::new();
    while let Some(application) = pending.pop() {
        let CoreType::Apply { constructor, args } = &application else {
            continue;
        };
        let Some((owner, template)) = templates.get(constructor) else {
            continue;
        };
        // An open generic signature may remain in a template catalog long
        // enough to be visited here. It describes no runtime identity and
        // must never become an admitted managed layout. Only applications
        // whose arguments no longer mention this declaration's parameters
        // are concrete struct instances.
        let parameters = template.parameter_names();
        if args
            .iter()
            .any(|argument| contains_parameter(argument, &parameters))
        {
            continue;
        }
        let canonical = super::super::expression::managed_semantic_contract(&application);
        if args.len() != parameters.len() || !seen.insert(canonical.clone()) {
            continue;
        }
        budget.reserve(SpecializationKind::Generic, &cores[*owner].module, 1)?;
        let values = parameters
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        let mut declaration = template.clone();
        let Some(body) = &template.core_body else {
            continue;
        };
        let mut body = super::super::generic_specialization::substitute(body, &parameters, &values);
        prepare_nested_record_storage(&mut body, |constructor, args| {
            if let Some((_, nested)) = templates.get(constructor) {
                if let Some(CoreType::Struct { fields, .. }) = &nested.core_body {
                    prepare_record_storage(fields, &nested.parameter_names(), args);
                }
            }
        });
        let CoreType::Struct { name, fields } = &mut body else {
            continue;
        };
        *name = canonical.clone();
        for field in fields.iter() {
            collect(&field.ty, &mut pending, &is_template);
        }
        declaration.name = canonical;
        declaration.params.clear();
        declaration.core_body = Some(body);
        cores[*owner].types.push(declaration);
    }
    Ok(())
}

fn contains_parameter(ty: &CoreType, parameters: &[String]) -> bool {
    match ty {
        CoreType::Named(name) => parameters.contains(name),
        CoreType::Apply { args, .. } | CoreType::Union(args) => {
            args.iter().any(|ty| contains_parameter(ty, parameters))
        }
        CoreType::List(element) => contains_parameter(element, parameters),
        CoreType::Tuple(elements) => elements.iter().any(|element| {
            let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) = element;
            contains_parameter(ty, parameters)
        }),
        CoreType::Struct { fields, .. } => fields
            .iter()
            .any(|field| contains_parameter(&field.ty, parameters)),
        CoreType::Map(fields) => fields
            .iter()
            .any(|field| contains_parameter(&field.value, parameters)),
        CoreType::Arrow {
            params,
            return_type,
        } => {
            params.iter().any(|ty| contains_parameter(ty, parameters))
                || contains_parameter(return_type, parameters)
        }
        CoreType::ValuedUnion { .. }
        | CoreType::Int
        | CoreType::IntLiteral(_)
        | CoreType::Float
        | CoreType::Number
        | CoreType::String
        | CoreType::Binary
        | CoreType::Atom
        | CoreType::Bool
        | CoreType::Term
        | CoreType::Deferred
        | CoreType::Dynamic
        | CoreType::Never
        | CoreType::AtomLiteral(_) => false,
    }
}

fn collect(ty: &CoreType, pending: &mut Vec<CoreType>, is_template: &impl Fn(&str) -> bool) {
    match ty {
        CoreType::Apply { constructor, args } => {
            // Only generic struct declarations can produce retained instances.
            // Nested arguments still contribute their own reachable layouts.
            if is_template(constructor) {
                pending.push(ty.clone());
            }
            for arg in args {
                collect(arg, pending, is_template);
            }
        }
        CoreType::List(element) => collect(element, pending, is_template),
        CoreType::Tuple(elements) => {
            for element in elements {
                let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) = element;
                collect(ty, pending, is_template);
            }
        }
        CoreType::Struct { fields, .. } => {
            for field in fields.iter() {
                collect(&field.ty, pending, is_template);
            }
        }
        CoreType::Map(fields) => {
            for field in fields {
                collect(&field.value, pending, is_template);
            }
        }
        CoreType::Arrow {
            params,
            return_type,
        } => {
            for parameter in params {
                collect(parameter, pending, is_template);
            }
            collect(return_type, pending, is_template);
        }
        CoreType::Union(variants) => {
            for variant in variants {
                collect(variant, pending, is_template);
            }
        }
        _ => {}
    }
}
