//! Concrete boundary-type recovery for compiler-generated `Dynamic` wrappers.

use super::generic_specialization::{infer_match_results, rebind_pattern, CallableTemplates};
use std::collections::HashMap;

use crate::terlan_typeck::{CoreExpr, CoreFunction, CorePattern, CoreTupleTypeElem, CoreType};

// Only checked scalar producers enter this representation. Keep the two
// source domains distinct even though both use the same tagged storage.
const DYNAMIC_SCALAR: &str = "$aot.dynamic_scalar";
const TERM_SCALAR: &str = "$aot.term_scalar";

pub(super) fn scalar_storage(ty: &CoreType) -> Option<CoreType> {
    let name = match ty {
        CoreType::Dynamic => DYNAMIC_SCALAR,
        CoreType::Term => TERM_SCALAR,
        _ => return None,
    };
    Some(CoreType::Named(name.into()))
}

fn scalar_domain(ty: &CoreType) -> Option<CoreType> {
    match ty {
        CoreType::Named(name) if name == TERM_SCALAR => Some(CoreType::Term),
        CoreType::Named(name) if name == DYNAMIC_SCALAR => Some(CoreType::Dynamic),
        _ => None,
    }
}

pub(super) fn is_scalar_storage(ty: &CoreType) -> bool {
    scalar_domain(ty).is_some()
}

pub(super) fn is_open_storage(ty: &CoreType) -> bool {
    is_scalar_storage(ty) || is_open_field(ty)
}

/// An explicit argument can describe a container holding open source
/// domains. Only adopt a checked storage witness when replacing its tags
/// reproduces the entire declared shape, including nominal identities.
pub(super) fn matches_open_storage(declared: &CoreType, witness: &CoreType) -> bool {
    if !witness.any_type(is_open_storage) || declared.any_type(is_open_storage) {
        return false;
    }
    source_type(witness) == source_type(declared)
}

fn source_type(ty: &CoreType) -> CoreType {
    // A provider signature may retain the qualified list application
    // while the caller has the intrinsic List. Normalize only standard
    // lists, never an unrelated nominal owner with the same layout.
    if let Some(item) = super::standard_abi::list_element(ty) {
        return CoreType::List(Box::new(source_type(item)));
    }
    scalar_domain(ty)
        .or_else(|| fields::field_domain(ty))
        .unwrap_or_else(|| ty.map_children(source_type))
}

/// Only the same source domain may join a proven local scalar with a
/// shared field. The latter is the storage that can hold both producers.
pub(super) fn shared_open_join(left: &CoreType, right: &CoreType) -> Option<CoreType> {
    if shared_scalar_storage(left).as_ref() == Some(right) {
        return Some(right.clone());
    }
    (shared_scalar_storage(right).as_ref() == Some(left)).then(|| left.clone())
}

pub(super) fn scalar_tags(ty: &CoreType) -> Option<&'static [CoreType]> {
    match ty {
        CoreType::Number => Some(&[CoreType::Int, CoreType::Float]),
        ty if is_scalar_storage(ty) => Some(&SCALARS),
        _ => None,
    }
}

const SCALARS: [CoreType; 5] = [
    CoreType::Int,
    CoreType::Float,
    CoreType::String,
    CoreType::Bool,
    CoreType::Atom,
];

mod application;
mod fields;
pub(super) use fields::{
    boxed_field, carries_values, is_open_field, prepare_aggregate_result, prepare_field_storage,
    prepare_mailbox_storage, prepare_nested_record_storage, prepare_open_payload,
    prepare_record_storage, prepare_shared_payload, prepare_stored_arguments,
    prepare_variant_fields, shared_scalar_storage,
};
mod numbers;
pub(super) use application::{
    callable_results, close_application_returns, declared_parameters, propagate_scalar_returns,
    specialize_open_inputs, VisibleResults,
};
pub(super) use numbers::{lower_numbers, mixed_number_result};

/// Recovers one concrete return type from a compiler-generated dynamic entry.
///
/// Recovery is structural and fail-closed. It handles only expression forms
/// whose complete type is recoverable from checked CoreIR without name
/// resolution or a second typechecker.
pub(super) fn inferred_dynamic_return_type(function: &CoreFunction) -> Option<CoreType> {
    if !function.core_return_type.as_ref()?.is_dynamic_type() {
        return None;
    }
    let body = function.clauses.first()?.body.core_expr.as_ref()?;
    infer_body_type(function, body)
}

/// Publish the specialized result before another call in the same scope
/// consumes it. Only a proven witness of the declared domain can close an
/// open result. Separate input slots may have different storage.
pub(super) fn close_specialized_return(function: &mut CoreFunction) {
    // Only the emitted signature fixes the layout. Substitution also runs
    // while discovering callback outputs and matching trait arguments.
    let Some(storage) = function.core_return_type.as_ref().and_then(scalar_storage) else {
        if application::constructs_result(function) {
            close_aggregate_return(function);
        }
        return;
    };
    let [clause] = function.clauses.as_slice() else {
        return;
    };
    let Some(body) = &clause.body.core_expr else {
        return;
    };
    if infer_body_type(function, body).as_ref() == Some(&storage) {
        function.return_type = storage.contract_text();
        function.core_return_type = Some(storage);
    }
}

/// A function with concrete parameters and a generic instantiation both
/// publish their result before callers select layouts for projections.
fn close_aggregate_return(function: &mut CoreFunction) {
    let Some(result) = &mut function.core_return_type else {
        return;
    };
    if prepare_aggregate_result(result) {
        function.return_type = result.contract_text();
    }
}

fn infer_body_type(function: &CoreFunction, body: &CoreExpr) -> Option<CoreType> {
    let variables = function
        .params
        .iter()
        .map(|parameter| {
            parameter
                .core_ty
                .clone()
                .map(|ty| (parameter.name.clone(), ty))
        })
        .collect::<Option<HashMap<_, _>>>()?;
    infer_expression_type(body, &variables)
}

/// Infers one unambiguous structural CoreIR expression type.
pub(super) fn infer_expression_type(
    expression: &CoreExpr,
    variables: &HashMap<String, CoreType>,
) -> Option<CoreType> {
    infer_with_fields(expression, variables, None)
}

// Keep a projected storage parameter through locals and control flow. Only
// the declaration-aware pass may select fields of a nominal application.
fn infer_with_fields(
    expression: &CoreExpr,
    variables: &HashMap<String, CoreType>,
    declarations: Option<(&CallableTemplates, &str)>,
) -> Option<CoreType> {
    let infer = |expr: &CoreExpr, scope: &HashMap<String, CoreType>| {
        infer_with_fields(expr, scope, declarations)
    };
    match expression {
        CoreExpr::FieldAccess { base, field } | CoreExpr::RecordAccess { base, field, .. } => {
            let (templates, module) = declarations?;
            templates.field_type(&infer(base, variables)?, field, module)
        }
        CoreExpr::Int(_) => Some(CoreType::Int),
        CoreExpr::Float(_) => Some(CoreType::Float),
        CoreExpr::Binary(_) => Some(CoreType::String),
        CoreExpr::Atom(value) => Some(CoreType::builtin_atom(value).unwrap_or(CoreType::Atom)),
        CoreExpr::Var(name) => variables
            .get(name)
            .cloned()
            .or_else(|| CoreType::implicit_value(name)),
        CoreExpr::Tuple(items) => items
            .iter()
            .map(|item| infer(item, variables).map(CoreTupleTypeElem::Type))
            .collect::<Option<Vec<_>>>()
            .map(CoreType::Tuple),
        CoreExpr::Map(fields) => {
            super::aggregate_types::infer_record_literal(fields, |field| infer(field, variables))
        }
        CoreExpr::List(items) => {
            let item = common_type(items.iter().map(|item| infer(item, variables)))?;
            Some(CoreType::List(Box::new(item)))
        }
        CoreExpr::Intrinsic(call) => {
            use super::task_values;
            let [value] = call.args.as_slice() else {
                return None;
            };
            // The initial alias pass has already materialized Task as its
            // private tagged tuple. Compare the body and signature at the
            // same phase so a returned payload can retain its input binder.
            task_values::intrinsic_result(
                &call.id,
                &[infer(value, variables)],
                task_values::storage,
            )
        }
        CoreExpr::Let { bindings, body } => {
            let mut scoped = variables.clone();
            for binding in bindings {
                let inferred = infer(&binding.value, &scoped);
                if let CorePattern::Var(name) = &binding.pattern {
                    // Effectful intermediates may have no recoverable type.
                    // Their names still shadow any outer value.
                    if let Some(ty) = inferred {
                        scoped.insert(name.clone(), ty);
                    } else {
                        scoped.remove(name);
                    }
                } else {
                    let (templates, module) = declarations?;
                    rebind_pattern(
                        &binding.pattern,
                        inferred.as_ref(),
                        &mut scoped,
                        templates,
                        module,
                    );
                }
            }
            infer(body, &scoped)
        }
        CoreExpr::Case { .. } | CoreExpr::Try { .. } => {
            let (templates, module) = declarations?;
            let results = infer_match_results(expression, variables, templates, module, infer)?;
            common_type(results.into_iter().map(Some))
        }
        CoreExpr::If { clauses } => {
            common_type(clauses.iter().map(|clause| infer(&clause.body, variables)))
        }
        CoreExpr::UnaryOp { operator, operand } => {
            let operand = infer(operand, variables)?;
            match operator.as_str() {
                "-" if matches!(operand, CoreType::Int | CoreType::Float) => Some(operand),
                "not" | "!" if operand == CoreType::Bool => Some(CoreType::Bool),
                _ => None,
            }
        }
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => infer_binary_type(operator, infer(left, variables)?, infer(right, variables)?),
        CoreExpr::Cast { expr, target_type } if target_type.is_dynamic_type() => {
            infer(expr, variables)
        }
        CoreExpr::Cast { target_type, .. } => Some(target_type.clone()),
        _ => None,
    }
}

/// Returns the one type shared by a nonempty sequence.
fn common_type(types: impl IntoIterator<Item = Option<CoreType>>) -> Option<CoreType> {
    let mut types = types.into_iter();
    let first = types.next()??;
    types.all(|ty| ty.as_ref() == Some(&first)).then_some(first)
}

/// Infers the result of one closed scalar binary operation.
fn infer_binary_type(operator: &str, left: CoreType, right: CoreType) -> Option<CoreType> {
    let numeric = matches!(left, CoreType::Int | CoreType::Float)
        && matches!(right, CoreType::Int | CoreType::Float);
    match operator {
        "+" | "-" | "*" | "/" if numeric => {
            Some(if left == CoreType::Float || right == CoreType::Float {
                CoreType::Float
            } else {
                CoreType::Int
            })
        }
        "div" | "rem" if left == CoreType::Int && right == CoreType::Int => Some(CoreType::Int),
        "==" | "!=" if left == right => Some(CoreType::Bool),
        "<" | "<=" | ">" | ">=" if numeric => Some(CoreType::Bool),
        "and" | "or" if left == CoreType::Bool && right == CoreType::Bool => Some(CoreType::Bool),
        _ => None,
    }
}

/// Materialize the checked result at value-producing exits before projection
/// and control simplification. Guards, inputs and cleanup keep their types.
pub(super) fn prepare_control_result(expr: &mut CoreExpr) {
    if let CoreExpr::Cast {
        expr: inner,
        target_type,
    } = expr
    {
        if matches!(target_type, CoreType::Term | CoreType::Dynamic)
            && matches!(
                inner.as_ref(),
                CoreExpr::If { .. }
                    | CoreExpr::Case { .. }
                    | CoreExpr::Try { .. }
                    | CoreExpr::Let { .. }
            )
        {
            let value = std::mem::replace(inner.as_mut(), CoreExpr::Int(0));
            *expr = super::case_lowering::contextualize_control_result(value, target_type);
        }
    }
}
