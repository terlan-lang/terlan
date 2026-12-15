//! Contextual expression inference for generic specialization.

use std::collections::{HashMap, HashSet};

use crate::compiler::native_ir::standard_abi;
use crate::support::js_binding_registry::{self, RecordFieldBound};
use crate::terlan_typeck::{
    CoreExpr, CoreFunction, CoreIntrinsicId, CoreMapTypeField, CorePrimitiveIntrinsic,
    CoreTupleTypeElem, CoreType,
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
        CoreExpr::Atom(value) if matches!(value.as_str(), "true" | "false") => Some(CoreType::Bool),
        CoreExpr::Atom(value) if matches!(value.as_str(), "Unit" | "unit") => {
            Some(CoreType::Named("Unit".into()))
        }
        CoreExpr::Atom(value) => Some(CoreType::AtomLiteral(value.clone())),
        CoreExpr::Var(name) if matches!(name.as_str(), "true" | "false") => Some(CoreType::Bool),
        CoreExpr::Var(name) if name == "Unit" => Some(CoreType::Named("Unit".into())),
        CoreExpr::Var(name) => variables
            .get(name)
            .cloned()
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
        CoreExpr::ListCons { head, tail } => infer_type(tail, variables, templates, module)
            .or_else(|| {
                infer_type(head, variables, templates, module)
                    .map(|element| CoreType::List(Box::new(element)))
            }),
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
        CoreExpr::List(items) => super::super::expression::homogeneous_list_type(items, |item| {
            infer_type(item, variables, templates, module)
        })
        .or_else(|| {
            let mut types = Vec::new();
            for item in items {
                match infer_type(item, variables, templates, module)? {
                    CoreType::Union(arms) => types.extend(arms),
                    ty => types.push(ty),
                }
            }
            let mut distinct = HashSet::new();
            types.retain(|ty| distinct.insert(ty.contract_text()));
            (types.len() > 1).then(|| CoreType::List(Box::new(CoreType::Union(types))))
        }),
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
        CoreExpr::Intrinsic(call)
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListIterator)
            ) =>
        {
            let receiver = infer_type(call.args.first()?, variables, templates, module)?;
            let element = list_element_type(&receiver)?.clone();
            Some(CoreType::Apply {
                constructor: "Iterator".to_string(),
                args: vec![element],
            })
        }
        CoreExpr::Intrinsic(call)
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(
                    CorePrimitiveIntrinsic::ListConcat
                        | CorePrimitiveIntrinsic::ListSubtract
                        | CorePrimitiveIntrinsic::ListPush
                        | CorePrimitiveIntrinsic::ListClear
                )
            ) =>
        {
            infer_type(call.args.first()?, variables, templates, module)
        }
        CoreExpr::Intrinsic(call)
            if call.id == CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapTake) =>
        {
            let receiver = infer_type(call.args.first()?, variables, templates, module)?;
            super::super::collection_intrinsic_specialization::receiver_intrinsics::typed_receiver_intrinsic(
                &receiver, "take", call.args.len(),
            ).map(|(_, result)| result)
        }
        CoreExpr::Intrinsic(call)
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(
                    CorePrimitiveIntrinsic::MapFromEntries | CorePrimitiveIntrinsic::SetFromList
                )
            ) =>
        {
            let inferred = if let CoreIntrinsicId::Primitive(intrinsic) = &call.id {
                call.args.first().and_then(|argument| {
                    let operand = infer_type(argument, variables, templates, module)?;
                    super::super::collection_intrinsic_specialization::receiver_intrinsics::collection_from_list_type(
                        intrinsic, &operand,
                    )
                })
            } else {
                None
            };
            inferred.or_else(|| Some(call.return_type.clone()))
        }
        CoreExpr::Intrinsic(call) => Some(call.return_type.clone()),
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
        CoreExpr::Case { scrutinee, clauses } => {
            branches::infer_case_type(scrutinee, clauses, variables, templates, module)
        }
        CoreExpr::FieldAccess { base, field } | CoreExpr::RecordAccess { base, field, .. } => {
            let base_type = infer_type(base, variables, templates, module)?;
            templates.field_type(&base_type, field, module)
        }
        CoreExpr::Cast { expr, target_type } if contains_implicit_generic_type(target_type) => {
            infer_type(expr, variables, templates, module)
        }
        CoreExpr::Cast { target_type, .. } => Some(target_type.clone()),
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
        CoreExpr::Call { function, args, .. }
            if matches!(variables.get(function), Some(CoreType::Arrow { .. })) =>
        {
            let CoreType::Arrow {
                params,
                return_type,
            } = variables.get(function)?
            else {
                unreachable!("guard requires an arrow type")
            };
            (params.len() == args.len()).then(|| return_type.as_ref().clone())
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
    let direct = callable_templates(templates, module, function, args.len());
    let fallback = if direct.is_some() {
        Vec::new()
    } else {
        // Checked generic trait calls retain their qualified trait operation
        // identity while the callable catalog contains concrete declaration-
        // site implementations. Preserve the method identity here and let
        // argument unification select the applicable implementation.
        let method = function.rsplit('.').next()?;
        let owner = function.strip_suffix(&format!(".{method}"))?;
        let checked_trait_owner = crate::terlan_typeck::bound_trait_dispatch_name(owner);
        let suffix = format!(".{method}");
        templates
            .functions
            .iter()
            .filter(|((_, arity), _)| *arity == args.len())
            .flat_map(|(_, candidates)| candidates.iter())
            .filter(|candidate| match checked_trait_owner {
                Some(owner) => candidate.trait_method.as_ref().is_some_and(|identity| {
                    identity.method == method
                        && (identity.trait_name == owner || identity.dispatch_owner() == owner)
                }),
                None => candidate.name.ends_with(&suffix),
            })
            .collect::<Vec<_>>()
    };
    // Inference only reads signatures. Borrow candidates so a fallback
    // lookup never copies the bodies of unrelated functions of equal arity.
    let candidates = direct.into_iter().flatten().chain(fallback.iter().copied());
    // Checked calls whose candidates share one concrete result need no
    // argument inference to determine that result. Performing it first walks
    // nested fluent receiver chains once per ancestor and grows exponentially.
    if let Some(result) = common_concrete_return_type(candidates.clone()) {
        return Some(result);
    }
    let mut matched_return = None;
    for candidate in candidates {
        let instantiated = templates.instantiate_constructors(candidate, type_args, module);
        let template = instantiated.as_ref();
        let Ok(mut values) = explicit_type_bindings(template, type_args) else {
            continue;
        };
        let Ok(argument_types) =
            infer_generic_argument_types(template, args, type_args, variables, templates, module)
        else {
            continue;
        };
        if template
            .params
            .iter()
            .zip(&argument_types)
            .any(|(parameter, argument)| {
                parameter.core_ty.as_ref().is_none_or(|expected| {
                    unify(expected, argument, &template.generic_params, &mut values).is_err()
                })
            })
        {
            continue;
        }
        // Output-only parameters can be fixed by declaration-site trait
        // conformance even though no value argument carries their types.
        templates.refine_generic_bounds(template, &mut values);
        let result = substitute(
            template.core_return_type.as_ref()?,
            &template.generic_params,
            &values,
        );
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

fn concrete_callable_signature(candidate: &CoreFunction) -> Option<CoreType> {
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

fn contextual_lambda_type(
    argument: &CoreExpr,
    expected: &CoreType,
    generic_params: &[String],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    let CoreExpr::Lam { params, body, .. } = argument else {
        return None;
    };
    let CoreType::Arrow {
        params: parameter_types,
        return_type,
    } = expected
    else {
        return None;
    };
    if params.len() != parameter_types.len()
        || parameter_types
            .iter()
            .any(|ty| contains_generic_parameter(ty, generic_params))
    {
        return None;
    }
    let mut locals = variables.clone();
    for (pattern, ty) in params.iter().zip(parameter_types) {
        super::pattern_types::bind_pattern_types_with_templates(
            pattern,
            ty,
            &mut locals,
            templates,
            module,
        );
    }
    let result = contextual_literal_type(body, return_type)
        .or_else(|| infer_type(body, &locals, templates, module))
        .or_else(|| {
            (!contains_generic_parameter(return_type, generic_params))
                .then(|| return_type.as_ref().clone())
        })?;
    Some(CoreType::Arrow {
        params: parameter_types.clone(),
        return_type: Box::new(result),
    })
}

fn infer_generic_argument_type(
    argument: &CoreExpr,
    generic_params: &[String],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    match argument {
        CoreExpr::Cast { expr, target_type }
            if contains_generic_parameter(target_type, generic_params) =>
        {
            infer_generic_argument_type(expr, generic_params, variables, templates, module)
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

pub(super) fn const_method_widened_fields(
    template: &CoreFunction,
    parameter: &CoreType,
) -> Option<&'static [serde_json::Value]> {
    if template.generic_bounds.iter().any(|bound| {
        let CoreType::Apply { constructor, args } = bound else {
            return false;
        };
        constructor == js_binding_registry::METHOD_APPLICATION_BOUND
            && matches!(&args[..], [CoreType::AtomLiteral(operation), _, input, _]
                if input == parameter && js_binding_registry::typescript_method_has_const_input(operation))
    }) {
        return Some(&[]);
    }

    // Generated callable results carry the same program as the argument bound.
    template.native_operation.as_ref()?;
    let CoreType::Apply { constructor, args } = template.core_return_type.as_ref()? else {
        return None;
    };
    let [CoreType::AtomLiteral(program), CoreType::Tuple(inputs)] = args.as_slice() else {
        return None;
    };
    if constructor != js_binding_registry::TYPESCRIPT_EVALUATE
        || !matches!(inputs.as_slice(), [CoreTupleTypeElem::Type(input)] if input == parameter)
    {
        return None;
    }
    js_binding_registry::typescript_argument_widened_fields(program)
}

fn is_conditional_field_parameter(template: &CoreFunction, parameter: &CoreType) -> bool {
    template.generic_bounds.iter().any(|bound| {
        matches!(bound, CoreType::Apply { constructor, args }
            if constructor == js_binding_registry::RECORD_CONDITIONAL_FIELD_TYPE_BOUND
                && matches!(args.as_slice(), [_, _, value] if value == parameter))
    })
}

fn infer_const_argument_type(
    expr: &CoreExpr,
    widened_fields: &[serde_json::Value],
    infer_leaf: &impl Fn(&CoreExpr) -> Option<CoreType>,
) -> Option<CoreType> {
    match expr {
        CoreExpr::Binary(source) => {
            let literal = serde_json::from_str::<String>(source).ok()?;
            Some(CoreType::Apply {
                constructor: js_binding_registry::STRING_LITERAL.into(),
                args: vec![CoreType::AtomLiteral(literal)],
            })
        }
        CoreExpr::Map(fields) => fields
            .iter()
            .map(|field| {
                let widened = widened_fields.iter().any(|key| {
                    key.as_str()
                        .is_some_and(|key| js_binding_registry::record_key_matches(&field.key, key))
                });
                let value = if widened {
                    infer_leaf(&field.value)?
                } else {
                    infer_const_argument_type(&field.value, &[], infer_leaf)?
                };
                Some(CoreMapTypeField {
                    key: field.key.clone(),
                    operator: ":".into(),
                    readonly: false,
                    value,
                })
            })
            .collect::<Option<_>>()
            .map(CoreType::Map),
        CoreExpr::List(items) | CoreExpr::Array(items) | CoreExpr::Tuple(items) => items
            .iter()
            .map(|item| {
                infer_const_argument_type(item, &[], infer_leaf).map(CoreTupleTypeElem::Type)
            })
            .collect::<Option<_>>()
            .map(CoreType::Tuple),
        _ => infer_leaf(expr),
    }
}

pub(super) fn infer_generic_argument_types(
    template: &CoreFunction,
    arguments: &[CoreExpr],
    type_args: &[CoreType],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Result<Vec<CoreType>, String> {
    let mut substitution = explicit_type_bindings(template, type_args)?;
    let mut concrete = vec![None; arguments.len()];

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
        let Some(inferred) = named_callable_type(argument, expected, variables, templates, module)
            .or_else(|| {
                infer_type(argument, variables, templates, module).filter(|ty| {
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
        unify(
            expected,
            &inferred,
            &template.generic_params,
            &mut substitution,
        )?;
        concrete[index] = Some(inferred);
    }
    templates.refine_generic_bounds(template, &mut substitution);
    let mut pending = (0..arguments.len()).collect::<Vec<_>>();
    while !pending.is_empty() {
        let mut deferred = Vec::new();
        let mut progressed = false;
        for index in pending {
            let parameter = &template.params[index];
            let argument = &arguments[index];
            let expected = parameter.core_ty.as_ref().ok_or_else(|| {
                "error[native_ir.generic_signature]: generic parameter type is absent".to_string()
            })?;
            let conditional_field = is_conditional_field_parameter(template, expected);
            if conditional_field {
                templates.refine_generic_bounds(template, &mut substitution);
            }
            let contextual_expected = substitute(expected, &template.generic_params, &substitution);
            let conditional_unknown = template.native_operation.is_some()
                && conditional_field
                && matches!(&contextual_expected, CoreType::Named(name)
                    if matches!(name.as_str(), "std.js.Unknown" | "std.js.Unknown.Unknown"));
            let inferred = conditional_unknown
                .then(|| contextual_expected.clone())
                .or_else(|| concrete[index].clone())
                .or_else(|| {
                    if !type_args.is_empty() {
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
                    contextual_lambda_type(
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
                    (needs_contextual_type(argument)
                        && !contains_generic_parameter(
                            &contextual_expected,
                            &template.generic_params,
                        ))
                    .then_some(contextual_expected.clone())
                })
                .or_else(|| {
                    infer_generic_argument_type(
                        argument,
                        &template.generic_params,
                        variables,
                        templates,
                        module,
                    )
                    .filter(|inferred| {
                        !super::contains_implicit_generic_type(inferred)
                            || super::contains_generic_parameter(
                                &contextual_expected,
                                &template.generic_params,
                            )
                    })
                })
                .or_else(|| {
                    // A JavaScript array keeps each element's host value. A
                    // heterogeneous list needs no single native element layout.
                    let is_array_conversion = template.native_operation.as_deref()
                        == Some("std.js.Array.from_list")
                        || template.trait_method.as_ref().is_some_and(|identity| {
                            identity.trait_name == "std.js.Array.ToArray"
                                && identity.method == "to_array"
                        });
                    if !is_array_conversion {
                        return None;
                    }
                    let CoreExpr::List(items) = argument else {
                        return None;
                    };
                    let mut types = Vec::new();
                    for item in items {
                        match infer_type(item, variables, templates, module)? {
                            CoreType::Union(arms) => types.extend(arms),
                            ty => types.push(ty),
                        }
                    }
                    let mut distinct = HashSet::new();
                    types.retain(|ty| distinct.insert(ty.contract_text()));
                    (types.len() > 1).then(|| CoreType::List(Box::new(CoreType::Union(types))))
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
                contextual_union_argument(contextual_expected, inferred, &template.generic_params);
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
    concrete
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "error[native_ir.generic_argument]: incomplete inference".to_string())
}

/// Binds declaration-order type arguments before contextual argument inference.
pub(super) fn explicit_type_bindings(
    template: &CoreFunction,
    type_args: &[CoreType],
) -> super::super::NativeIrResult<HashMap<String, CoreType>> {
    if type_args.is_empty() {
        return Ok(HashMap::new());
    }
    if type_args.len() != template.generic_params.len() {
        return Err(format!(
            "error[native_ir.generic_arity]: `{}` expects {} type arguments, found {}",
            template.name,
            template.generic_params.len(),
            type_args.len(),
        )
        .into());
    }
    Ok(template
        .generic_params
        .iter()
        .cloned()
        .zip(type_args.iter().cloned())
        .collect())
}

fn list_element_type(ty: &CoreType) -> Option<&CoreType> {
    match ty {
        CoreType::List(element) => Some(element),
        CoreType::Apply { constructor, args }
            if constructor.rsplit('.').next() == Some("List") && args.len() == 1 =>
        {
            Some(&args[0])
        }
        _ => None,
    }
}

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

pub(super) fn needs_contextual_type(expr: &CoreExpr) -> bool {
    matches!(
        expr,
        CoreExpr::List(_)
            | CoreExpr::Tuple(_)
            | CoreExpr::Map(_)
            | CoreExpr::ConstructorCall { .. }
    )
}

pub(in crate::compiler::native_ir) fn contains_implicit_generic_type(ty: &CoreType) -> bool {
    let mut names = HashSet::new();
    collect_implicit_generic_params(ty, &mut names);
    !names.is_empty()
}
