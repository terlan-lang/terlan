//! Contextual expression inference for generic specialization.

use std::collections::{HashMap, HashSet};

use crate::compiler::native_ir::expression::contextual_literal;
use crate::compiler::native_ir::standard_abi;
use crate::support::js_binding_registry::{self, RecordFieldBound};
use crate::terlan_typeck::{
    CoreExpr, CoreFunction, CoreIntrinsicId, CoreMapTypeField, CoreTupleTypeElem, CoreType,
};

use super::generic_unification::contextual_union_argument;
use super::{
    callable_templates, collect_implicit_generic_params, contains_generic_parameter,
    contextual_binding_literal_type, contextual_literal_type, record_key_literal,
    record_key_parameter, substitute, unify, CallableTemplates,
};

#[cfg(test)]
#[path = "inference_scope_test.rs"]
mod scope_tests;

#[path = "inference/branches.rs"]
mod branches;

#[path = "inference/trait_callables.rs"]
mod trait_callables;
pub(super) use trait_callables::qualified_trait_callable;

pub(in crate::compiler::native_ir) fn infer_type(
    expr: &CoreExpr,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    match expr {
        CoreExpr::Int(_) => Some(CoreType::Int),
        CoreExpr::Float(_) => Some(CoreType::Float),
        CoreExpr::Binary(_) => Some(CoreType::String),
        CoreExpr::Atom(value) if value == "unit" => Some(CoreType::unit()),
        CoreExpr::Atom(value) => Some(CoreType::atom_value(value)),
        CoreExpr::Var(name) => variables
            .get(name)
            .cloned()
            .or_else(|| CoreType::implicit_value(name))
            .or_else(|| unambiguous_callable_type(name, templates, module)),
        CoreExpr::RemoteFunRef {
            module,
            function,
            arity,
        } => {
            let identity = (format!("{module}.{function}"), *arity);
            let [candidate] = templates.functions.get(&identity)?.as_slice() else {
                return None;
            };
            concrete_callable_signature(candidate)
        }
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => {
            if params.len() != parameter_types.len() {
                return None;
            }
            let types = parameter_types
                .iter()
                .cloned()
                .collect::<Option<Vec<_>>>()?;
            let mut locals = variables.clone();
            for (pattern, ty) in params.iter().zip(&types) {
                for name in
                    super::super::expression::free_variable_analysis::pattern_bound_names(pattern)
                {
                    locals.remove(&name);
                }
                super::pattern_types::bind_pattern_types_with_templates(
                    pattern,
                    ty,
                    &mut locals,
                    templates,
                    module,
                );
            }
            Some(CoreType::Arrow {
                params: types,
                return_type: Box::new(infer_type(body, &locals, templates, module)?),
            })
        }
        CoreExpr::ListCons { head, tail } => {
            let tail = infer_type(tail, variables, templates, module);
            match tail {
                Some(CoreType::List(ref ty)) if **ty == CoreType::Never => {
                    infer_type(head, variables, templates, module)
                        .map(|element| CoreType::List(Box::new(element)))
                }
                None => infer_type(head, variables, templates, module)
                    .map(|element| CoreType::List(Box::new(element))),
                list => list,
            }
        }
        CoreExpr::Let { bindings, body } => {
            let mut locals = variables.clone();
            for binding in bindings {
                let ty = infer_type(&binding.value, &locals, templates, module);
                for name in super::super::expression::free_variable_analysis::pattern_bound_names(
                    &binding.pattern,
                ) {
                    locals.remove(&name);
                }
                if let Some(ty) = ty {
                    super::pattern_types::bind_pattern_types_with_templates(
                        &binding.pattern,
                        &ty,
                        &mut locals,
                        templates,
                        module,
                    );
                }
            }
            infer_type(body, &locals, templates, module)
        }
        CoreExpr::List(items) | CoreExpr::Array(items) => {
            let list = super::super::expression::checked_list_type(items, |item| {
                infer_type(item, variables, templates, module)
            })?;
            match (expr, list) {
                (CoreExpr::Array(_), CoreType::List(element)) => {
                    Some(super::super::collections::array_type(items.len(), *element))
                }
                (_, ty) => Some(ty),
            }
        }
        CoreExpr::Tuple(items) => items
            .iter()
            .map(|item| infer_type(item, variables, templates, module).map(CoreTupleTypeElem::Type))
            .collect::<Option<Vec<_>>>()
            .map(CoreType::Tuple),
        CoreExpr::Map(fields) => fields
            .iter()
            .map(|field| {
                infer_type(&field.value, variables, templates, module).map(|value| {
                    CoreMapTypeField {
                        key: field.key.clone(),
                        operator: ":".to_string(),
                        readonly: false,
                        value,
                    }
                })
            })
            .collect::<Option<Vec<_>>>()
            .map(CoreType::Map),
        CoreExpr::RecordConstruct { name, fields } => {
            super::constructor_signatures::infer_record(name, fields, variables, templates, module)
        }
        CoreExpr::RecordUpdate { base, .. } => infer_type(base, variables, templates, module),
        CoreExpr::ConstructorCall {
            constructor,
            constructor_identity,
            type_args,
            args,
        } if super::super::collection_intrinsic_specialization::is_std_map_constructor(
            constructor,
            constructor_identity.as_deref(),
        ) =>
        {
            if args.is_empty() && type_args.len() == 2 {
                return Some(CoreType::Apply {
                    constructor: "Map".to_string(),
                    args: type_args.clone(),
                });
            }
            let entries = args
                .iter()
                .map(|entry| infer_type(entry, variables, templates, module))
                .collect::<Option<Vec<_>>>()?;
            super::super::collection_intrinsic_specialization::positional_map_type(&entries)
        }
        CoreExpr::ConstructorCall {
            constructor,
            constructor_identity,
            type_args,
            args,
        } => {
            let identity = constructor_identity.as_deref().unwrap_or(constructor);
            let inferred =
                infer_call_type(identity, args, type_args, variables, templates, module)?;
            Some(templates.nominal_constructor_result(identity, inferred, module))
        }
        CoreExpr::Intrinsic(call) => {
            if let CoreIntrinsicId::Primitive(intrinsic) = &call.id {
                return super::super::collection_intrinsic_specialization::receiver_intrinsics::specialized_result(
                    intrinsic, &call.return_type, || infer_type(call.args.first()?, variables, templates, module)
                );
            }
            Some(call.return_type.clone())
        }
        CoreExpr::MutableReceiverCall {
            receiver,
            method,
            target,
            args,
            ..
        } => {
            let arity = args.len() + 1;
            target
                .as_ref()
                .and_then(|target| {
                    let name = format!("{}.{}", target.module, target.function);
                    common_concrete_return_type(callable_templates(
                        templates, module, &name, arity,
                    )?)
                })
                .or_else(|| {
                    let receiver = infer_type(receiver, variables, templates, module)?;
                    templates.receiver_result(method, arity, &receiver, module)
                })
        }
        CoreExpr::RemoteCall {
            type_args,
            module: owner,
            function,
            args,
        } if owner == "__receiver__" => {
            let receiver = infer_type(args.first()?, variables, templates, module)?;
            super::super::collection_intrinsic_specialization::receiver_intrinsics::typed_receiver_intrinsic(
                &receiver,
                function,
                args.len(),
            )
            .map(|(_, result)| result)
            .or_else(|| templates.receiver_result(function, args.len(), &receiver, module))
            .or_else(|| {
                let callable = templates.receiver_callable(function, args.len(), &receiver, module)?;
                infer_call_type(&callable, args, type_args, variables, templates, module)
            })
        }
        CoreExpr::UnaryOp { operator, .. } if matches!(operator.as_str(), "not" | "!") => {
            Some(CoreType::Bool)
        }
        CoreExpr::UnaryOp { operator, operand } if operator == "-" => {
            infer_type(operand, variables, templates, module)
        }
        CoreExpr::UnaryOp { operator, operand } if operator == "~" => {
            (infer_type(operand, variables, templates, module) == Some(CoreType::Int))
                .then_some(CoreType::Int)
        }
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => super::super::expression::infer_core_binary_type(
            operator,
            infer_type(left, variables, templates, module),
            infer_type(right, variables, templates, module),
        ),
        CoreExpr::If { clauses } => {
            let inferred = clauses
                .iter()
                .map(|clause| infer_type(&clause.body, variables, templates, module))
                .collect::<Option<Vec<_>>>()?;
            branches::common_branch_type(inferred)
        }
        CoreExpr::Case { scrutinee, clauses } if !clauses.is_empty() => {
            branches::infer_match_type(scrutinee, clauses, &[], variables, templates, module)
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            ..
        } => branches::infer_match_type(
            body,
            of_clauses,
            catch_clauses,
            variables,
            templates,
            module,
        ),
        CoreExpr::FieldAccess { base, field } | CoreExpr::RecordAccess { base, field, .. } => {
            let base_type = infer_type(base, variables, templates, module)?;
            templates.field_type(&base_type, field, module)
        }
        CoreExpr::Cast { expr, target_type } if templates.has_open_owner(target_type, module) => {
            Some(
                scalar_cast_target(expr, target_type, variables, templates, module)
                    .unwrap_or_else(|| target_type.clone()),
            )
        }
        CoreExpr::Cast { expr, target_type } if contains_implicit_generic_type(target_type) => {
            infer_type(expr, variables, templates, module)
        }
        CoreExpr::Cast { target_type, .. } => Some(target_type.clone()),
        CoreExpr::Index { base, index } => {
            let ty = infer_type(base, variables, templates, module)?;
            super::super::collections::projection_type(&ty, index).cloned()
        }
        CoreExpr::FunctionCall { callee, args } => {
            let ty = infer_type(callee, variables, templates, module)?;
            standard_abi::invocation_result(&ty, args.len())
        }
        CoreExpr::Call { function, args, .. } if variables.contains_key(function) => {
            standard_abi::invocation_result(variables.get(function)?, args.len())
        }
        CoreExpr::Call {
            function,
            args,
            type_args,
        } if function == "IndexGet.get_at" && args.len() == 2 => {
            let ty = infer_type(&args[0], variables, templates, module)?;
            super::super::collections::projection_type(&ty, &args[1])
                .cloned()
                .or_else(|| {
                    infer_call_type(function, args, type_args, variables, templates, module)
                })
        }
        CoreExpr::Call { function, args, .. }
            if function.rsplit('.').next() == Some("unwrap") && args.len() == 1 =>
        {
            match infer_type(&args[0], variables, templates, module)? {
                CoreType::Apply { constructor, args }
                    if standard_abi::message(&constructor) && args.len() == 1 =>
                {
                    args.into_iter().next()
                }
                _ => None,
            }
        }
        CoreExpr::Call {
            type_args,
            function,
            args,
        } => infer_call_type(function, args, type_args, variables, templates, module),
        _ => None,
    }
}

fn infer_call_type(
    function: &str,
    args: &[CoreExpr],
    type_args: &[CoreType],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    // A nested call can be inspected before its own rewrite. The receiver
    // witness never occupies a user-supplied generic parameter slot.
    let receiver = super::super::application::receiver_type_evidence(type_args);
    let type_args = &type_args[usize::from(receiver.is_some())..];
    let direct = callable_templates(templates, module, function, args.len());
    let mut fallback = Vec::new();
    if direct.is_none() {
        // A generic body can still use the checked source name after its
        // overloads have acquired internal names. Stay within that provider
        // before considering same-named trait operations in other modules.
        use super::super::application::mutable_receivers::source_receiver_method_name;
        let qualified = if function.contains('.') {
            function.to_owned()
        } else {
            format!("{module}.{function}")
        };
        fallback.extend(
            templates
                .functions
                .range((qualified.clone(), 0)..)
                .take_while(|((name, _), _)| name.starts_with(&qualified))
                .filter(|((name, arity), _)| {
                    *arity == args.len() && source_receiver_method_name(name) == qualified
                })
                .flat_map(|(_, candidates)| candidates),
        );
    }
    if direct.is_none() && fallback.is_empty() {
        // Checked generic trait calls retain their qualified trait operation
        // identity while the callable catalog contains concrete declaration-
        // site implementations. Preserve the method identity here and let
        // argument unification select the applicable implementation.
        let (owner, method) = function.rsplit_once('.')?;
        let bound = crate::terlan_typeck::bound_trait_dispatch_name(owner);
        fallback.extend(trait_callables::trait_candidates(
            templates,
            bound.unwrap_or(owner),
            method,
            args.len(),
        ));
        if bound.is_none() && fallback.is_empty() {
            let suffix = format!(".{method}");
            fallback.extend(
                templates
                    .functions
                    .iter()
                    .filter(|((name, arity), _)| *arity == args.len() && name.ends_with(&suffix))
                    .flat_map(|(_, candidates)| candidates),
            );
        }
    }
    // Inference only reads signatures. Borrow candidates so a fallback
    // lookup never copies the bodies of unrelated functions of equal arity.
    let candidates = direct.into_iter().flatten().chain(fallback.iter().copied());
    // A common concrete result avoids exponentially revisiting each nested receiver.
    if let Some(result) = common_concrete_return_type(candidates.clone()) {
        return Some(result);
    }
    let mut matched_return = None;
    for candidate in candidates {
        let instantiated = templates.instantiate_constructors(candidate, type_args, module);
        let template = instantiated.as_ref();
        let Ok(evidence) = infer_generic_argument_types(
            template,
            Arguments::Inspect(args),
            type_args,
            variables,
            templates,
            module,
            receiver,
        ) else {
            continue;
        };
        let mut result = substitute(
            template.core_return_type.as_ref()?,
            &template.generic_params,
            &evidence.substitution,
        );
        // Pattern bindings need the emitted aggregate layout even if no
        // input argument carries the payload (for example a receive).
        super::super::dynamic_return::prepare_aggregate_result(&mut result);
        if matched_return
            .as_ref()
            .is_some_and(|prior| prior != &result)
        {
            return None;
        }
        matched_return = Some(result);
    }
    matched_return
}

/// Resolves a checked bare function value from its contextual arrow arity.
pub(super) fn named_callable_type(
    argument: &CoreExpr,
    expected: &CoreType,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    let CoreExpr::Var(function) = argument else {
        return None;
    };
    let CoreType::Arrow { params, .. } = expected else {
        return None;
    };
    if let Some(ty) = variables.get(function) {
        return matches!(ty, CoreType::Arrow { .. }).then(|| ty.clone());
    }
    let candidates = callable_templates(templates, module, function, params.len())?;
    let mut signatures = candidates.iter().filter_map(concrete_callable_signature);
    let signature = signatures.next()?;
    signatures
        .all(|candidate| candidate == signature)
        .then_some(signature)
}

/// Recovers function values nested in aggregates only when their scoped name
/// has one concrete signature; overloaded or open-generic values need context.
fn unambiguous_callable_type(
    function: &str,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    let name = if function.contains('.') {
        function.to_string()
    } else {
        format!("{module}.{function}")
    };
    let mut candidates = templates
        .functions
        .range((name.clone(), 0)..=(name, usize::MAX))
        .flat_map(|(_, candidates)| candidates);
    let signature = concrete_callable_signature(candidates.next()?)?;
    for candidate in candidates {
        if concrete_callable_signature(candidate)? != signature {
            return None;
        }
    }
    Some(signature)
}

pub(in crate::compiler::native_ir) fn concrete_callable_signature(
    candidate: &CoreFunction,
) -> Option<CoreType> {
    let params = candidate
        .params
        .iter()
        .map(|parameter| parameter.core_ty.clone())
        .collect::<Option<Vec<_>>>()?;
    let return_type = candidate.core_return_type.clone()?;
    (!contains_generic_parameter(&return_type, &candidate.generic_params)
        && params
            .iter()
            .all(|ty| !contains_generic_parameter(ty, &candidate.generic_params)))
    .then(|| CoreType::Arrow {
        params,
        return_type: Box::new(return_type),
    })
}

pub(super) fn scalar_cast_target(
    expr: &CoreExpr,
    target: &CoreType,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    let payload = infer_generic_argument_type(expr, &[], variables, templates, module)?;
    templates.scalar_application(target, &payload, module)
}

fn infer_generic_argument_type(
    argument: &CoreExpr,
    generic_params: &[String],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    match argument {
        CoreExpr::Cast { target_type, .. } if templates.has_open_owner(target_type, module) => {
            infer_type(argument, variables, templates, module)
        }
        CoreExpr::Cast { expr, target_type }
            if contains_generic_parameter(target_type, generic_params)
                || (super::super::expression::needs_contextual_type(expr)
                    && target_type
                        .any_type(|ty| matches!(ty, CoreType::Term | CoreType::Dynamic))) =>
        {
            let inferred =
                infer_generic_argument_type(expr, generic_params, variables, templates, module)?;
            // Fixed arrays use a list payload after literal annotation.
            // Their checked length survives replacement of the element binder.
            if let (Some((length, _)), CoreExpr::List(items), CoreType::List(element)) = (
                super::super::collections::fixed_array(target_type),
                expr.as_ref(),
                &inferred,
            ) {
                return (items.len() == length)
                    .then(|| super::super::collections::array_type(length, (**element).clone()));
            }
            Some(inferred)
        }
        CoreExpr::Cast { expr, target_type }
            if matches!(
                (expr.as_ref(), target_type),
                (CoreExpr::Tuple(_), CoreType::Tuple(_)) | (CoreExpr::List(_), CoreType::List(_))
            ) =>
        {
            // Collection annotations describe storage. The producer still
            // owns any opaque applications nested in the literal.
            let semantic =
                infer_generic_argument_type(expr, generic_params, variables, templates, module);
            Some(
                semantic
                    .filter(|ty| {
                        ty != target_type
                            && templates.matches_opaque_storage(ty, target_type, module)
                    })
                    .unwrap_or_else(|| target_type.clone()),
            )
        }
        CoreExpr::List(items) if !items.is_empty() => {
            super::super::expression::homogeneous_list_type(items, |item| {
                infer_generic_argument_type(item, generic_params, variables, templates, module)
            })
            .or_else(|| infer_type(argument, variables, templates, module))
        }
        CoreExpr::Tuple(items) => items
            .iter()
            .map(|item| {
                infer_generic_argument_type(item, generic_params, variables, templates, module)
                    .map(CoreTupleTypeElem::Type)
            })
            .collect::<Option<Vec<_>>>()
            .map(CoreType::Tuple),
        _ => infer_type(argument, variables, templates, module),
    }
}

#[path = "inference/const_arguments.rs"]
mod const_arguments;
pub(super) use const_arguments::const_method_widened_fields;
use const_arguments::{infer_const_argument_type, is_conditional_field_parameter};

fn infer_prepared_argument_types(
    template: &CoreFunction,
    arguments: &[CoreExpr],
    inputs: explicit::CallInputs<'_>,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Result<ArgumentEvidence, String> {
    let mut substitution = inputs.substitution;
    let with_receiver = |index, ty| {
        explicit::select_argument_type(index, ty, inputs.receiver, &template.generic_params)
    };
    let mut concrete = vec![None; arguments.len()];
    // Union discovery visits each operand before contextual binding. Reuse
    // that observation within this call, including an unknown result. Walking
    // a generic receiver twice at every level doubles the work per link.
    let mut observed = vec![None; arguments.len()];
    let mut lambda_count = 0;
    // Function values and declared unions carry more type information than
    // constructor literals. Apply their checked signatures first so inference
    // does not depend on source argument order or narrow a union to the one
    // constructor visible in a literal row.
    for (index, (parameter, argument)) in template.params.iter().zip(arguments).enumerate() {
        let expected = parameter.core_ty.as_ref().ok_or_else(|| {
            "error[native_ir.generic_signature]: generic parameter type is absent".to_string()
        })?;
        if is_conditional_field_parameter(template, expected) {
            continue;
        }
        // A typed lambda supplies the same input evidence as a named
        // callback. Bind only slots shared with a contextual literal. The
        // body still needs the ordinary pass to infer its result.
        if let (
            CoreType::Arrow { params, .. },
            CoreExpr::Lam {
                parameter_types, ..
            },
        ) = (expected, argument)
        {
            for (slot, domain) in params.iter().zip(parameter_types) {
                let (CoreType::Named(name), Some(domain)) = (slot, domain) else {
                    continue;
                };
                if template.generic_params.contains(name)
                    && !substitution.contains_key(name)
                    && !contains_implicit_generic_type(domain)
                    && !domain.contains_dynamic()
                    && template.params.iter().zip(arguments).any(|(param, arg)| {
                        param.core_ty.as_ref() == Some(slot) && contextual_literal(arg, domain)
                    })
                {
                    substitution.insert(
                        name.clone(),
                        templates.nominal_inferred_type(domain.clone(), module),
                    );
                }
            }
        }
        // A lambda cannot be a union. Infer its body once its inputs are known.
        if matches!(argument, CoreExpr::Lam { .. }) {
            lambda_count += 1;
            continue;
        }
        let Some(inferred) = named_callable_type(argument, expected, variables, templates, module)
            .or_else(|| {
                let ty = infer_type(argument, variables, templates, module);
                // Casts and aggregate literals have their own contextual rules.
                if !matches!(
                    argument,
                    CoreExpr::Cast { .. } | CoreExpr::List(_) | CoreExpr::Tuple(_)
                ) {
                    observed[index] = Some(ty.clone());
                }
                ty.filter(|ty| {
                    matches!(ty, CoreType::Union(_))
                        && !contains_generic_parameter(ty, &template.generic_params)
                })
            })
        else {
            continue;
        };
        // The argument pass below restores applied record types inside union
        // arms. Bind the same witnesses here, before the first substitution
        // can pin a generic parameter to an expanded record layout.
        let inferred = templates.nominal_inferred_type(inferred, module);
        let inferred = if matches!(expected, CoreType::Named(_) | CoreType::Union(_)) {
            contextual_union_argument(
                substitute(expected, &template.generic_params, &substitution),
                inferred,
                &template.generic_params,
            )
        } else {
            inferred
        };
        let inferred = with_receiver(index, inferred);
        unify(
            expected,
            &inferred,
            &template.generic_params,
            &mut substitution,
        )?;
        concrete[index] = Some(inferred);
    }
    let mut pending: Vec<_> = (0..arguments.len()).collect();
    // Bound owners supply storage as well as a source type. Solve them
    // before lambdas, even when a callback is the first source operand.
    if lambda_count > 1 || (lambda_count == 1 && !template.generic_bounds.is_empty()) {
        pending.sort_by_key(|&i| matches!(arguments[i], CoreExpr::Lam { .. }));
    }
    while !pending.is_empty() {
        // Retry deferred arguments with the previous pass's owner witnesses.
        templates.refine_generic_bounds(template, &mut substitution);
        let mut deferred = Vec::new();
        let mut progressed = false;
        for slot in 0..pending.len() {
            let first = pending[slot];
            let lambda = matches!(arguments[first], CoreExpr::Lam { .. });
            let expected = template.params[first].core_ty.as_ref().ok_or_else(|| {
                "error[native_ir.generic_signature]: generic parameter type is absent".to_string()
            })?;
            let conditional_field = is_conditional_field_parameter(template, expected);
            if conditional_field || lambda {
                templates.refine_generic_bounds(template, &mut substitution);
            }
            // An annotated lambda can still lack the storage witness which
            // another callback supplies. Use the same dependency order as
            // overload selection before falling back to literal inference.
            let ready =
                (lambda && lambda_count > 1 && slot + 1 < pending.len() && !conditional_field)
                    .then(|| {
                        super::ready_callback(
                            pending[slot..].iter().copied(),
                            |index| {
                                template.params[index]
                                    .core_ty
                                    .as_ref()
                                    .filter(|ty| !is_conditional_field_parameter(template, ty))
                            },
                            &template.generic_params,
                            &substitution,
                        )
                    })
                    .flatten();
            let (expected, contextual_expected) = if let Some((offset, ty)) = ready {
                pending.swap(slot, slot + offset);
                let solved = template.params[pending[slot]]
                    .core_ty
                    .as_ref()
                    .expect("checked callback signature");
                (solved, ty)
            } else {
                (
                    expected,
                    substitute(expected, &template.generic_params, &substitution),
                )
            };
            let index = pending[slot];
            let argument = &arguments[index];
            let conditional_unknown = template.native_operation.is_some()
                && conditional_field
                && matches!(&contextual_expected, CoreType::Named(name)
                    if matches!(name.as_str(), "std.js.Unknown" | "std.js.Unknown.Unknown"));
            let inferred = conditional_unknown
                .then(|| contextual_expected.clone())
                .or_else(|| concrete[index].clone())
                .or_else(|| {
                    if inputs.explicit {
                        return None;
                    }
                    let widened_fields = const_method_widened_fields(template, expected)?;
                    infer_const_argument_type(argument, widened_fields, &|item| {
                        infer_type(item, variables, templates, module)
                    })
                })
                .or_else(|| {
                    (matches!(argument, CoreExpr::Binary(_))
                        && record_key_parameter(template, expected))
                    .then(|| record_key_literal(argument))
                    .flatten()
                })
                .or_else(|| {
                    super::contextual_arguments::contextual_lambda_type(
                        argument,
                        &contextual_expected,
                        &template.generic_params,
                        variables,
                        templates,
                        module,
                    )
                })
                .or_else(|| contextual_binding_literal_type(argument, &contextual_expected))
                .or_else(|| contextual_literal_type(argument, &contextual_expected))
                .or_else(|| {
                    (contextual_literal(argument, &contextual_expected)
                        // A source annotation supplies a domain, not the
                        // runtime storage of an open field in the literal.
                        && !contextual_expected.any_type(|ty| matches!(ty, CoreType::Term | CoreType::Dynamic))
                        && !contains_generic_parameter(
                            &contextual_expected,
                            &template.generic_params,
                        ))
                    .then_some(contextual_expected.clone())
                })
                .or_else(|| {
                    observed[index].clone().unwrap_or_else(|| {
                        infer_generic_argument_type(
                            argument,
                            &template.generic_params,
                            variables,
                            templates,
                            module,
                        )
                    })
                    .filter(|inferred| {
                        !super::contains_implicit_generic_type(inferred)
                            || super::contains_generic_parameter(
                                &contextual_expected,
                                &template.generic_params,
                            )
                    })
                })
                .or_else(|| {
                    (!contains_generic_parameter(&contextual_expected, &template.generic_params))
                        .then_some(contextual_expected.clone())
                });
            let Some(inferred) = inferred else {
                deferred.push(index);
                continue;
            };
            let inferred = templates.nominal_inferred_type(inferred, module);
            let inferred =
                if inputs.explicit && matches!(argument, CoreExpr::RecordConstruct { .. }) {
                    templates
                        .contextual_record_storage(&contextual_expected, &inferred, module)
                        .unwrap_or(inferred)
                } else {
                    inferred
                };
            let inferred =
                contextual_union_argument(contextual_expected, inferred, &template.generic_params);
            let inferred = with_receiver(index, inferred);
            let mut refined = substitution.clone();
            let direct = unify(expected, &inferred, &template.generic_params, &mut refined);
            let incomplete = template.generic_params.iter().any(|parameter| {
                contains_generic_parameter(expected, std::slice::from_ref(parameter))
                    && !refined.contains_key(parameter)
            });
            let result = if direct.is_err() || incomplete {
                // Checked generic values can reach native specialization in
                // their transparent storage form. Unify that storage against
                // the declaration's equally expanded shape so nominal type
                // parameters remain available to a receiver result.
                refined = substitution.clone();
                let expanded = templates.pattern_type(expected, module);
                unify(&expanded, &inferred, &template.generic_params, &mut refined)
            } else {
                direct
            };
            result.map_err(|error| {
                format!(
                    "{error}; while specializing argument {} of `{}/{}` from `{}`",
                    index + 1,
                    template.name,
                    template.arity,
                    argument.contract_text()
                )
            })?;
            substitution = refined;
            concrete[index] = Some(inferred);
            if index == 0
                && template.generic_bounds.iter().any(|bound| {
                    matches!(bound, CoreType::Apply { constructor, .. }
                        if RecordFieldBound::from_canonical_name(constructor).is_some())
                })
            {
                templates.refine_generic_bounds(template, &mut substitution);
            }
            progressed = true;
        }
        if !progressed {
            let index = deferred[0];
            let expected = template.params[index].core_ty.as_ref().ok_or_else(|| {
                "error[native_ir.generic_signature]: generic parameter type is absent".to_string()
            })?;
            let contextual_expected = substitute(expected, &template.generic_params, &substitution);
            return Err(format!(
                "error[native_ir.generic_argument]: cannot infer argument {} for `{}/{}` from `{}` against contextual type `{}`",
                index + 1,
                template.name,
                template.arity,
                arguments[index].contract_text(),
                contextual_expected.contract_text(),
            ));
        }
        pending = deferred;
    }
    templates.refine_generic_bounds(template, &mut substitution);
    templates.prepare_message_binding(
        template.core_return_type.as_ref(),
        &mut substitution,
        module,
    );
    // A later argument can establish storage for an earlier callback's
    // open domains. Its body is specialized before the outer call, so use
    // the final evidence here. Keep refinements and distinct owners intact.
    if substitution
        .values()
        .any(|ty| ty.any_type(super::super::dynamic_return::is_open_storage))
    {
        for (parameter, actual) in template.params.iter().zip(&mut concrete) {
            let (Some(declared), Some(actual)) = (&parameter.core_ty, actual) else {
                continue;
            };
            if actual.any_type(|ty| matches!(ty, CoreType::Term | CoreType::Dynamic)) {
                let witness = substitute(declared, &template.generic_params, &substitution);
                if super::super::dynamic_return::matches_open_storage(actual, &witness) {
                    *actual = witness;
                }
            }
        }
    }
    let types = concrete
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "error[native_ir.generic_argument]: incomplete inference".to_string())?;
    Ok(ArgumentEvidence {
        types,
        substitution,
    })
}

#[path = "inference/explicit.rs"]
mod explicit;
pub(super) use explicit::{infer_generic_argument_types, ArgumentEvidence, Arguments};

pub(super) fn common_concrete_return_type<'a>(
    candidates: impl IntoIterator<Item = &'a CoreFunction>,
) -> Option<CoreType> {
    let mut candidates = candidates.into_iter();
    let first = candidates.next()?;
    let result = first.core_return_type.as_ref()?;
    if contains_generic_parameter(result, &first.generic_params)
        || candidates.any(|candidate| {
            candidate.core_return_type.as_ref() != Some(result)
                || contains_generic_parameter(result, &candidate.generic_params)
        })
    {
        return None;
    }
    Some(result.clone())
}

pub(super) fn common_concrete_parameter_types(
    candidates: &[CoreFunction],
) -> Option<Vec<CoreType>> {
    let first = candidates.first()?;
    let parameters = first
        .params
        .iter()
        .map(|parameter| parameter.core_ty.clone())
        .collect::<Option<Vec<_>>>()?;
    if parameters
        .iter()
        .any(|ty| contains_generic_parameter(ty, &first.generic_params))
        || candidates.iter().skip(1).any(|candidate| {
            candidate.params.len() != parameters.len()
                || candidate
                    .params
                    .iter()
                    .zip(&parameters)
                    .any(|(parameter, expected)| {
                        parameter.core_ty.as_ref() != Some(expected)
                            || contains_generic_parameter(
                                parameter
                                    .core_ty
                                    .as_ref()
                                    .expect("parameter equality checked first"),
                                &candidate.generic_params,
                            )
                    })
        })
    {
        return None;
    }
    Some(parameters)
}

pub(in crate::compiler::native_ir) fn contains_implicit_generic_type(ty: &CoreType) -> bool {
    if ty.contains_deferred() {
        return true;
    }
    let mut names = HashSet::new();
    collect_implicit_generic_params(ty, &mut names);
    !names.is_empty()
}
