//! Restores concrete generic collection result types before NativeIR lowering.

use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{
    core_primitive_intrinsic_return_type, core_type_from_text, CoreEffectSet, CoreExpr,
    CoreIntrinsicCall, CoreIntrinsicId, CoreLetBinding, CoreModule, CorePattern,
    CorePrimitiveIntrinsic, CoreType,
};

#[path = "collection_intrinsic_specialization/expected_constructors.rs"]
mod expected_constructors;
pub(super) use expected_constructors::{
    annotate_expected_structural_constructors, annotate_function_result_constructors,
};
mod comprehension;
mod record;
mod task_intrinsics;
pub(super) use comprehension::bind_generator;
use comprehension::specialize_comprehension;
mod expected_new;
pub(super) use expected_new::contextual_tuple_elements;
use expected_new::{
    specialize_collection_new_bindings, specialize_expected_collection_new,
    specialize_parameter_arguments,
};
pub(super) mod receiver_intrinsics;
use receiver_intrinsics::*;
mod type_helpers;
use type_helpers::*;
pub(super) use type_helpers::{
    is_std_map_constructor, named_field_type, option_element, positional_map_type,
};

#[derive(Clone)]
pub(super) struct FunctionSignature {
    pub(super) generic_params: Vec<String>,
    pub(super) params: Vec<CoreType>,
    pub(super) result: CoreType,
}

pub(super) type FunctionTypes = HashMap<(String, String, usize), FunctionSignature>;

pub(super) fn specialize_collection_intrinsic_results(
    cores: &mut [CoreModule],
) -> Result<(), String> {
    specialize_collection_intrinsic_results_selected(cores, None)
}

/// Refreshes only functions rewritten after the full specialization pass.
pub(super) fn specialize_selected_collection_intrinsic_results(
    cores: &mut [CoreModule],
    selected: &HashSet<(String, String, usize)>,
) -> Result<(), String> {
    if selected.is_empty() {
        return Ok(());
    }
    specialize_collection_intrinsic_results_selected(cores, Some(selected))
}

fn specialize_collection_intrinsic_results_selected(
    cores: &mut [CoreModule],
    selected: Option<&HashSet<(String, String, usize)>>,
) -> Result<(), String> {
    let mut function_types = cores
        .iter()
        .flat_map(|core| {
            core.functions.iter().filter_map(|function| {
                let result = function
                    .core_return_type
                    .clone()
                    .or_else(|| core_type_from_text(&function.return_type))?;
                let params = function
                    .params
                    .iter()
                    .map(|parameter| {
                        parameter
                            .core_ty
                            .clone()
                            .or_else(|| core_type_from_text(&parameter.ty))
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some((
                    (core.module.clone(), function.name.clone(), function.arity),
                    FunctionSignature {
                        generic_params: super::generic_specialization::generic_parameters(function),
                        params,
                        result,
                    },
                ))
            })
        })
        .collect::<FunctionTypes>();
    for core in cores.iter() {
        for declaration in &core.types {
            if let Some(body) = declaration.core_body.clone() {
                function_types.insert(
                    (core.module.clone(), nominal_type_key(&declaration.name), 0),
                    FunctionSignature {
                        generic_params: declaration.params.clone(),
                        params: Vec::new(),
                        result: body,
                    },
                );
            }
        }
    }
    // Signatures are fixed for this pass. A generated module may contain
    // most of the work, so let workers claim disjoint functions individually.
    let mut tasks = Vec::new();
    for core in cores {
        for function in &mut core.functions {
            if selected.is_none_or(|selected| {
                selected.contains(&(core.module.clone(), function.name.clone(), function.arity))
            }) {
                tasks.push((core.module.as_str(), function));
            }
        }
    }
    let count = crate::compiler_workers::limit(tasks.len(), 16);
    let pending = std::sync::Mutex::new(tasks.into_iter());
    crate::compiler_workers::for_each_mut(
        "native-collection-specialization",
        &mut vec![(); count],
        count,
        |_| {
            loop {
                let Some((module, function)) = pending.lock().unwrap().next() else {
                    break;
                };
                let parameter_variables = function
                    .params
                    .iter()
                    .filter_map(|parameter| {
                        parameter
                            .core_ty
                            .clone()
                            .map(|ty| (parameter.name.clone(), ty))
                    })
                    .collect::<HashMap<_, _>>();
                for clause in &mut function.clauses {
                    let mut variables = parameter_variables.clone();
                    for (pattern, parameter) in clause.core_patterns.iter().zip(&function.params) {
                        if let (Some(pattern), Some(ty)) = (pattern, &parameter.core_ty) {
                            bind_pattern(pattern, ty, &mut variables);
                        }
                    }
                    if let Some(body) = clause.body.core_expr.as_mut() {
                        if let Some(return_type) = function.core_return_type.as_ref() {
                            specialize_expected_collection_new(
                                body,
                                return_type,
                                &function_types,
                                module,
                            );
                            annotate_expected_structural_constructors(body, return_type);
                        }
                        specialize_expr(body, &variables, &function_types, module);
                    }
                }
            }
            Ok(())
        },
    )
}

pub(super) fn specialize_expr(
    expr: &mut CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    if let Some(result) = task_intrinsics::specialize_receiver(expr, variables, functions, module) {
        return Some(result);
    }
    match expr {
        CoreExpr::Int(_) => Some(CoreType::Int),
        CoreExpr::Float(_) => Some(CoreType::Float),
        CoreExpr::Binary(_) => Some(CoreType::String),
        CoreExpr::Atom(value) if matches!(value.as_str(), "true" | "false") => Some(CoreType::Bool),
        CoreExpr::Atom(value) if value == "Unit" => Some(CoreType::Named("Unit".to_string())),
        CoreExpr::Atom(value) => Some(CoreType::AtomLiteral(value.clone())),
        CoreExpr::Var(name) if matches!(name.as_str(), "true" | "false") => Some(CoreType::Bool),
        CoreExpr::Var(_) => specialize_variable(expr, variables),
        // A callback can supply the only witness for a collection element.
        // Use the exact overload picked before this pass so a case scrutinee
        // never captures the writer's type parameter as a local type name.
        CoreExpr::RemoteFunRef {
            module: owner,
            function,
            arity,
        } => {
            let signature = functions.get(&(owner.clone(), function.clone(), *arity))?;
            signature
                .generic_params
                .is_empty()
                .then(|| CoreType::Arrow {
                    params: signature.params.clone(),
                    return_type: Box::new(signature.result.clone()),
                })
        }
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => specialize_lambda(params, parameter_types, body, variables, functions, module),
        CoreExpr::FieldAccess { base, field } | CoreExpr::RecordAccess { base, field, .. } => {
            let base_type = specialize_expr(base, variables, functions, module)?;
            // A literal has no parameter or return signature to carry its layout.
            // Preserve the full product so every field is evaluated exactly once.
            if matches!(base.as_ref(), CoreExpr::Map(_)) && matches!(base_type, CoreType::Map(_)) {
                let literal = std::mem::replace(base.as_mut(), CoreExpr::Map(Vec::new()));
                **base = CoreExpr::Cast {
                    expr: Box::new(literal),
                    target_type: base_type.clone(),
                };
            }
            named_field_type_with_nominals(&base_type, field, functions, module)
        }
        CoreExpr::RecordConstruct { name, fields } => {
            record::specialize(name, fields, variables, functions, module)
        }
        CoreExpr::Map(fields) => {
            let inferred = fields
                .iter_mut()
                .map(|field| {
                    specialize_expr(&mut field.value, variables, functions, module).map(|value| {
                        crate::terlan_typeck::CoreMapTypeField {
                            key: field.key.clone(),
                            operator: ":".into(),
                            readonly: false,
                            value,
                        }
                    })
                })
                .collect::<Vec<_>>();
            inferred
                .into_iter()
                .collect::<Option<Vec<_>>>()
                .map(CoreType::Map)
        }
        CoreExpr::Tuple(items) => items
            .iter_mut()
            .map(|item| {
                specialize_expr(item, variables, functions, module)
                    .map(crate::terlan_typeck::CoreTupleTypeElem::Type)
            })
            .collect::<Option<Vec<_>>>()
            .map(CoreType::Tuple),
        CoreExpr::List(items) => {
            let element = specialize_elements(items, variables, functions, module)
                .unwrap_or(CoreType::Dynamic);
            let ty = CoreType::List(Box::new(element));
            preserve_inferred_list_type(expr, &ty, functions, module);
            Some(ty)
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            lift,
        } => specialize_comprehension(
            expr.as_mut(),
            generators,
            guards,
            lift,
            variables,
            functions,
            module,
        ),
        CoreExpr::ConstructorCall {
            type_args: _,
            constructor,
            constructor_identity,
            args,
        } if is_std_list_constructor(constructor, constructor_identity.as_deref()) => {
            let element = specialize_elements(args, variables, functions, module);
            let items = CoreExpr::List(std::mem::take(args));
            let Some(element) = element else {
                *expr = items;
                return None;
            };
            let list_type = CoreType::List(Box::new(element));
            *expr = CoreExpr::Cast {
                expr: Box::new(items),
                target_type: list_type.clone(),
            };
            Some(list_type)
        }
        CoreExpr::ConstructorCall {
            type_args: _,
            constructor,
            constructor_identity,
            args,
        } if is_std_set_constructor(constructor, constructor_identity.as_deref()) => {
            let element = specialize_elements(args, variables, functions, module)
                .unwrap_or_else(|| CoreType::Named("Unit".to_string()));
            let set_type = CoreType::Apply {
                constructor: "Set".to_string(),
                args: vec![element],
            };
            let values = CoreExpr::List(std::mem::take(args));
            *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::SetFromList),
                args: vec![values],
                return_type: set_type.clone(),
                effects: CoreEffectSet {
                    effects: Vec::new(),
                },
                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
            });
            Some(set_type)
        }
        CoreExpr::ConstructorCall {
            type_args: _,
            constructor,
            constructor_identity,
            args,
        } if is_std_map_constructor(constructor, constructor_identity.as_deref()) => {
            let entry_types = args
                .iter_mut()
                .map(|entry| specialize_expr(entry, variables, functions, module))
                .collect::<Option<Vec<_>>>()?;
            let map_type = positional_map_type(&entry_types)?;
            let constructor = std::mem::replace(expr, CoreExpr::Atom("Unit".to_string()));
            *expr = CoreExpr::Cast {
                expr: Box::new(constructor),
                target_type: map_type.clone(),
            };
            Some(map_type)
        }
        CoreExpr::ListCons { head, tail } => {
            let head_type = specialize_expr(head, variables, functions, module);
            let list = specialize_expr(tail, variables, functions, module)
                .or_else(|| head_type.map(|head| CoreType::List(Box::new(head))))?;
            // Preserve the tuple schema before a lexical binding is lowered
            // to a managed reference that only carries its storage identity.
            if matches!(head.as_ref(), CoreExpr::Tuple(_)) {
                if let Some(element) = list_element(&list) {
                    specialize_expected_collection_new(head, element, functions, module);
                }
            }
            Some(list)
        }
        CoreExpr::Index { base, index } => {
            let base_type = specialize_expr(base, variables, functions, module);
            specialize_expr(index, variables, functions, module);
            let element = base_type.as_ref().and_then(list_element)?.clone();
            let base = std::mem::replace(base, Box::new(CoreExpr::List(Vec::new())));
            let index = std::mem::replace(index, Box::new(CoreExpr::Int(0)));
            let args = vec![*base, *index];
            *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListGet),
                args,
                return_type: element.clone(),
                effects: CoreEffectSet {
                    effects: Vec::new(),
                },
                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
            });
            Some(element)
        }
        CoreExpr::Call {
            function,
            args,
            type_args,
        } => {
            // Lexical callables shadow named functions, including unique names
            // found in other modules by the signature fallback.
            if let Some(local_type) = variables.get(function) {
                for argument in args.iter_mut() {
                    specialize_expr(argument, variables, functions, module);
                }
                return match local_type {
                    CoreType::Arrow {
                        params,
                        return_type,
                    } if params.len() == args.len() => Some(return_type.as_ref().clone()),
                    _ => None,
                };
            }
            let signature = function_signature(functions, module, function, args.len()).cloned();
            let argument_types = args
                .iter_mut()
                .map(|argument| specialize_expr(argument, variables, functions, module))
                .collect::<Vec<_>>();
            if let Some(signature) = signature.as_ref() {
                specialize_parameter_arguments(args, &argument_types, signature, functions, module);
            }
            if function == "IndexGet.get_at" && args.len() == 2 {
                if let Some(element) = argument_types
                    .first()
                    .and_then(Option::as_ref)
                    .and_then(list_element)
                {
                    let return_type = element.clone();
                    *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                        id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListGet),
                        args: std::mem::take(args),
                        return_type: return_type.clone(),
                        effects: CoreEffectSet {
                            effects: Vec::new(),
                        },
                        span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                    });
                    return Some(return_type);
                }
            }
            if module == "std.collections.List" {
                if let Some(list) = argument_types
                    .first()
                    .and_then(Option::as_ref)
                    .and_then(list_element)
                {
                    if let Some(intrinsic) = list_receiver_intrinsic(function, args.len()) {
                        let return_type = list_intrinsic_return_type(list, &intrinsic);
                        *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                            id: CoreIntrinsicId::Primitive(intrinsic),
                            args: std::mem::take(args),
                            return_type: return_type.clone(),
                            effects: CoreEffectSet {
                                effects: Vec::new(),
                            },
                            span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                        });
                        return Some(return_type);
                    }
                }
            }
            if let Some(("std.collections.List", name)) = function.rsplit_once('.') {
                if let Some(list) = argument_types
                    .first()
                    .and_then(Option::as_ref)
                    .and_then(list_element)
                {
                    if let Some(intrinsic) = list_receiver_intrinsic(name, args.len()) {
                        let return_type = list_intrinsic_return_type(list, &intrinsic);
                        *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                            id: CoreIntrinsicId::Primitive(intrinsic),
                            args: std::mem::take(args),
                            return_type: return_type.clone(),
                            effects: CoreEffectSet {
                                effects: Vec::new(),
                            },
                            span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                        });
                        return Some(return_type);
                    }
                }
            }
            if let Some(set) = argument_types.first().and_then(Option::as_ref) {
                if set_element(set).is_some() {
                    let name = function.rsplit('.').next().unwrap_or(function);
                    if let Some(intrinsic) = set_receiver_intrinsic(name, args.len()) {
                        let return_type = set_intrinsic_return_type(&intrinsic, set);
                        *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                            id: CoreIntrinsicId::Primitive(intrinsic),
                            args: std::mem::take(args),
                            return_type: return_type.clone(),
                            effects: CoreEffectSet {
                                effects: Vec::new(),
                            },
                            span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                        });
                        return Some(return_type);
                    }
                }
            }
            signature.as_ref().and_then(|signature| {
                instantiated_result_type(signature, type_args, &argument_types)
            })
        }
        CoreExpr::RemoteCall {
            module: owner,
            function,
            args,
            type_args,
        } => {
            let signature = functions
                .get(&(owner.clone(), function.clone(), args.len()))
                .cloned();
            let argument_types = args
                .iter_mut()
                .map(|argument| specialize_expr(argument, variables, functions, module))
                .collect::<Vec<_>>();
            if let Some(signature) = signature.as_ref() {
                specialize_parameter_arguments(args, &argument_types, signature, functions, module);
            }
            if owner.rsplit('.').next() == Some("__receiver__") {
                if let Some(receiver) = argument_types.first().and_then(Option::as_ref) {
                    if matches!(receiver, CoreType::String) {
                        if let Some(intrinsic) =
                            crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic(
                                "std.core.String",
                                function,
                                args.len(),
                            )
                        {
                            let return_type = core_primitive_intrinsic_return_type(&intrinsic);
                            *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                                id: CoreIntrinsicId::Primitive(intrinsic),
                                args: std::mem::take(args),
                                return_type: return_type.clone(),
                                effects: CoreEffectSet {
                                    effects: Vec::new(),
                                },
                                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                            });
                            return Some(return_type);
                        }
                    } else if is_bitstring(receiver) {
                        if let Some(intrinsic) = bitstring_receiver_intrinsic(function, args.len())
                        {
                            let return_type = bitstring_intrinsic_return_type(&intrinsic);
                            *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                                id: CoreIntrinsicId::Primitive(intrinsic),
                                args: std::mem::take(args),
                                return_type: return_type.clone(),
                                effects: CoreEffectSet {
                                    effects: Vec::new(),
                                },
                                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                            });
                            return Some(return_type);
                        }
                    } else if is_bytes(receiver) {
                        if let Some(intrinsic) = bytes_receiver_intrinsic(function, args.len()) {
                            let return_type = bytes_intrinsic_return_type(&intrinsic);
                            *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                                id: CoreIntrinsicId::Primitive(intrinsic),
                                args: std::mem::take(args),
                                return_type: return_type.clone(),
                                effects: CoreEffectSet {
                                    effects: Vec::new(),
                                },
                                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                            });
                            return Some(return_type);
                        }
                    } else if map_elements(receiver).is_some() {
                        if let Some(intrinsic) = map_receiver_intrinsic(function, args.len()) {
                            let return_type = map_intrinsic_return_type(&intrinsic, receiver);
                            *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                                id: CoreIntrinsicId::Primitive(intrinsic),
                                args: std::mem::take(args),
                                return_type: return_type.clone(),
                                effects: CoreEffectSet {
                                    effects: Vec::new(),
                                },
                                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                            });
                            return Some(return_type);
                        }
                    } else if set_element(receiver).is_some() {
                        if let Some(intrinsic) = set_receiver_intrinsic(function, args.len()) {
                            let return_type = set_intrinsic_return_type(&intrinsic, receiver);
                            *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                                id: CoreIntrinsicId::Primitive(intrinsic),
                                args: std::mem::take(args),
                                return_type: return_type.clone(),
                                effects: CoreEffectSet {
                                    effects: Vec::new(),
                                },
                                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                            });
                            return Some(return_type);
                        }
                    } else if let Some(list) = list_element(receiver) {
                        if let Some(intrinsic) = list_receiver_intrinsic(function, args.len()) {
                            let return_type = list_intrinsic_return_type(list, &intrinsic);
                            *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                                id: CoreIntrinsicId::Primitive(intrinsic),
                                args: std::mem::take(args),
                                return_type: return_type.clone(),
                                effects: CoreEffectSet {
                                    effects: Vec::new(),
                                },
                                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                            });
                            return Some(return_type);
                        }
                    }
                }
            }
            if owner == "std.collections.List" {
                if let Some(list) = argument_types
                    .first()
                    .and_then(Option::as_ref)
                    .and_then(list_element)
                {
                    if let Some(intrinsic) = list_receiver_intrinsic(function, args.len()) {
                        let return_type = list_intrinsic_return_type(list, &intrinsic);
                        *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                            id: CoreIntrinsicId::Primitive(intrinsic),
                            args: std::mem::take(args),
                            return_type: return_type.clone(),
                            effects: CoreEffectSet {
                                effects: Vec::new(),
                            },
                            span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                        });
                        return Some(return_type);
                    }
                }
            }
            if owner == "std.collections.Set" {
                if let Some(set) = argument_types.first().and_then(Option::as_ref) {
                    if set_element(set).is_some() {
                        if let Some(intrinsic) = set_receiver_intrinsic(function, args.len()) {
                            let return_type = set_intrinsic_return_type(&intrinsic, set);
                            *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                                id: CoreIntrinsicId::Primitive(intrinsic),
                                args: std::mem::take(args),
                                return_type: return_type.clone(),
                                effects: CoreEffectSet {
                                    effects: Vec::new(),
                                },
                                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                            });
                            return Some(return_type);
                        }
                    }
                }
            }
            signature.as_ref().and_then(|signature| {
                instantiated_result_type(signature, type_args, &argument_types)
            })
        }
        CoreExpr::MutableReceiverCall {
            receiver,
            method,
            args,
            effects,
            ..
        } => {
            let receiver_type = specialize_receiver(receiver, variables, functions, module);
            let argument_types = args
                .iter_mut()
                .map(|argument| specialize_expr(argument, variables, functions, module))
                .collect::<Vec<_>>();
            let receiver_type =
                refine_mutating_receiver(receiver, receiver_type, method, &argument_types)?;
            let receiver_type = Some(receiver_type);
            let arity = args.len() + 1;
            if let Some(map) = receiver_type
                .as_ref()
                .filter(|ty| map_elements(ty).is_some())
            {
                let intrinsic = map_receiver_intrinsic(method, arity)?;
                let mut operands = Vec::with_capacity(arity);
                operands.push((**receiver).clone());
                operands.append(args);
                *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                    id: CoreIntrinsicId::Primitive(intrinsic),
                    args: operands,
                    return_type: map.clone(),
                    effects: effects.clone(),
                    span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                });
                return Some(map.clone());
            }
            if let Some(set) = receiver_type
                .as_ref()
                .filter(|ty| set_element(ty).is_some())
            {
                let intrinsic = set_receiver_intrinsic(method, arity)?;
                let mut operands = Vec::with_capacity(arity);
                operands.push((**receiver).clone());
                operands.append(args);
                *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                    id: CoreIntrinsicId::Primitive(intrinsic),
                    args: operands,
                    return_type: set.clone(),
                    effects: effects.clone(),
                    span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                });
                return Some(set.clone());
            }
            let list = receiver_type.as_ref().and_then(|ty| list_element(ty))?;
            let intrinsic = list_receiver_intrinsic(method, arity)?;
            let return_type = list_intrinsic_return_type(list, &intrinsic);
            let mut operands = Vec::with_capacity(arity);
            operands.push((**receiver).clone());
            operands.append(args);
            *expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
                id: CoreIntrinsicId::Primitive(intrinsic),
                args: operands,
                return_type: return_type.clone(),
                effects: effects.clone(),
                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
            });
            Some(return_type)
        }
        CoreExpr::Intrinsic(call) => {
            let argument_types =
                specialize_intrinsic_arguments(call, variables, functions, module)?;
            task_intrinsics::specialize_result(call, &argument_types);
            specialize_declared_effect_result(call, &argument_types, functions);
            preserve_list_operands(&mut call.args, &argument_types, functions, module);
            normalize_empty_collection_constructor(call);
            if let CoreIntrinsicId::Primitive(intrinsic) = &call.id {
                if *intrinsic == CorePrimitiveIntrinsic::SetNew
                    && set_element(&call.return_type).is_some_and(is_dynamic_type)
                {
                    // An unconstrained empty set has no observable element
                    // representation. Give it the zero-sized Unit witness so
                    // direct AOT retains a closed schema without inventing a
                    // dynamic managed-field ABI. Any typed consumer or later
                    // mutation has already retargeted SetNew above.
                    call.return_type = CoreType::Apply {
                        constructor: "Set".to_string(),
                        args: vec![CoreType::Named("Unit".to_string())],
                    };
                }
                if let Some(list) = argument_types.first().and_then(Option::as_ref) {
                    if let Some(element) = list_element(list) {
                        call.return_type = match intrinsic {
                            CorePrimitiveIntrinsic::ListGet => element.clone(),
                            CorePrimitiveIntrinsic::ListFirst => CoreType::Apply {
                                constructor: "Option".to_string(),
                                args: vec![element.clone()],
                            },
                            CorePrimitiveIntrinsic::ListRest => CoreType::Apply {
                                constructor: "Option".to_string(),
                                args: vec![list.clone()],
                            },
                            CorePrimitiveIntrinsic::ListIterator => CoreType::Apply {
                                constructor: "Iterator".to_string(),
                                args: vec![element.clone()],
                            },
                            CorePrimitiveIntrinsic::ListConcat
                            | CorePrimitiveIntrinsic::ListSubtract
                            | CorePrimitiveIntrinsic::ListPush
                            | CorePrimitiveIntrinsic::ListClear => list.clone(),
                            _ => call.return_type.clone(),
                        };
                        if let Some(result) = collection_from_list_type(intrinsic, list) {
                            call.return_type = result;
                        }
                    }
                }
                if let Some(map) = argument_types.first().and_then(Option::as_ref) {
                    if let Some((key, value)) = map_elements(map) {
                        call.return_type = match intrinsic {
                            CorePrimitiveIntrinsic::MapGet => option(value.clone()),
                            CorePrimitiveIntrinsic::MapTake => CoreType::Tuple(vec![
                                crate::terlan_typeck::CoreTupleTypeElem::Type(option(
                                    value.clone(),
                                )),
                                crate::terlan_typeck::CoreTupleTypeElem::Type(map.clone()),
                            ]),
                            CorePrimitiveIntrinsic::MapIterator => CoreType::Apply {
                                constructor: "Iterator".to_string(),
                                args: vec![CoreType::Tuple(vec![
                                    crate::terlan_typeck::CoreTupleTypeElem::Type(key.clone()),
                                    crate::terlan_typeck::CoreTupleTypeElem::Type(value.clone()),
                                ])],
                            },
                            CorePrimitiveIntrinsic::MapPut
                            | CorePrimitiveIntrinsic::MapRemove
                            | CorePrimitiveIntrinsic::MapClear => map.clone(),
                            _ => call.return_type.clone(),
                        };
                    }
                }
                if let Some(set) = argument_types.first().and_then(Option::as_ref) {
                    if let Some(element) = set_element(set) {
                        call.return_type = match intrinsic {
                            CorePrimitiveIntrinsic::SetIsEmpty
                            | CorePrimitiveIntrinsic::SetContains => CoreType::Bool,
                            CorePrimitiveIntrinsic::SetSize => CoreType::Int,
                            CorePrimitiveIntrinsic::SetIterator => CoreType::Apply {
                                constructor: "Iterator".to_string(),
                                args: vec![element.clone()],
                            },
                            CorePrimitiveIntrinsic::SetAdd
                            | CorePrimitiveIntrinsic::SetRemove
                            | CorePrimitiveIntrinsic::SetClear => set.clone(),
                            _ => call.return_type.clone(),
                        };
                    }
                }
                if *intrinsic == CorePrimitiveIntrinsic::IteratorNext {
                    if let Some(iterator) = argument_types.first().and_then(Option::as_ref) {
                        if let Some(element) = iterator_element(iterator) {
                            call.return_type = option(CoreType::Map(vec![
                                crate::terlan_typeck::CoreMapTypeField {
                                    key: "value".to_string(),
                                    operator: ":".to_string(),
                                    readonly: false,
                                    value: element.clone(),
                                },
                                crate::terlan_typeck::CoreMapTypeField {
                                    key: "next".to_string(),
                                    operator: ":".to_string(),
                                    readonly: false,
                                    value: iterator.clone(),
                                },
                            ]));
                        }
                    }
                }
            }
            Some(call.return_type.clone())
        }
        CoreExpr::Let { bindings, body } => {
            specialize_collection_new_bindings(bindings, body, variables, functions, module);
            let mut variables = variables.clone();
            let mut binding_index = 0;
            while binding_index < bindings.len() {
                let unit_result_pattern = functionalize_collection_receiver_binding(
                    &mut bindings[binding_index],
                    &variables,
                );
                let binding = &mut bindings[binding_index];
                let ty = specialize_expr(&mut binding.value, &variables, functions, module);
                replace_binding_type(&binding.pattern, ty.as_ref(), &mut variables);
                if let Some(pattern) = unit_result_pattern {
                    bindings.insert(
                        binding_index + 1,
                        CoreLetBinding {
                            pattern,
                            value: CoreExpr::Atom("Unit".to_string()),
                        },
                    );
                }
                binding_index += 1;
            }
            specialize_expr(body, &variables, functions, module)
        }
        CoreExpr::Case { scrutinee, clauses } => {
            let scrutinee_type = specialize_expr(scrutinee, variables, functions, module);
            if let Some(ty) = scrutinee_type.as_ref() {
                if matches!(
                    scrutinee.as_ref(),
                    CoreExpr::Call { .. } | CoreExpr::Tuple(_)
                ) {
                    let call =
                        std::mem::replace(scrutinee.as_mut(), CoreExpr::Atom("Unit".to_string()));
                    **scrutinee = CoreExpr::Cast {
                        expr: Box::new(call),
                        target_type: ty.clone(),
                    };
                }
            }
            let mut result = (!clauses.is_empty()).then_some(CoreType::Never);
            for clause in clauses {
                let mut variables = variables.clone();
                if let Some(scrutinee_type) = scrutinee_type.as_ref() {
                    bind_pattern(&clause.pattern, scrutinee_type, &mut variables);
                }
                if let Some(guard) = clause.guard.as_mut() {
                    specialize_expr(guard, &variables, functions, module);
                }
                let branch = specialize_expr(&mut clause.body, &variables, functions, module);
                merge_witness(&mut result, branch);
            }
            result
        }
        CoreExpr::If { clauses } => {
            let mut result = (!clauses.is_empty()).then_some(CoreType::Never);
            for clause in clauses {
                specialize_expr(&mut clause.condition, variables, functions, module);
                let branch = specialize_expr(&mut clause.body, variables, functions, module);
                merge_witness(&mut result, branch);
            }
            result
        }
        CoreExpr::Cast { expr, target_type } => {
            let inferred = expected_new::specialize_cast_contents(
                expr,
                target_type,
                variables,
                functions,
                module,
            );
            // Constructor adapters may leave a symbolic collection witness
            // around a mutation whose receiver has since become concrete.
            if (map_elements(target_type).is_some() || set_element(target_type).is_some())
                && super::generic_specialization::contains_implicit_generic_type(target_type)
                && inferred.as_ref().is_some_and(|ty| {
                    !super::generic_specialization::contains_implicit_generic_type(ty)
                })
            {
                *target_type = inferred
                    .as_ref()
                    .expect("checked concrete collection")
                    .clone();
            }
            let unresolved_list = super::empty_list_values::is_bottom_list(target_type)
                || list_element(target_type).is_some_and(is_dynamic_type);
            if unresolved_list
                && inferred.as_ref().is_some_and(|inferred| {
                    matches!(inferred, CoreType::List(_))
                        && !super::empty_list_values::is_bottom_list(inferred)
                        && !list_element(inferred).is_some_and(is_dynamic_type)
                })
            {
                *target_type = inferred.expect("guard requires an inferred concrete list");
            }
            Some(target_type.clone())
        }
        CoreExpr::UnaryOp { operand, .. } => specialize_expr(operand, variables, functions, module),
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => {
            let left_type = specialize_expr(left, variables, functions, module);
            let right_type = specialize_expr(right, variables, functions, module);
            if operator == ".." {
                return Some(CoreType::Named("std.range.Range.Range".to_string()));
            }
            if operator == "in" {
                return Some(CoreType::Bool);
            }
            if matches!(operator.as_str(), "==" | "!=") {
                if let Some(expected) = right_type.as_ref() {
                    specialize_expected_collection_new(left, expected, functions, module);
                    annotate_expected_structural_constructors(left, expected);
                }
                if let Some(expected) = left_type.as_ref() {
                    specialize_expected_collection_new(right, expected, functions, module);
                    annotate_expected_structural_constructors(right, expected);
                }
            }
            if matches!(
                operator.as_str(),
                "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or"
            ) {
                Some(CoreType::Bool)
            } else {
                left_type.or(right_type)
            }
        }
        _ => {
            visit_children(expr, variables, functions, module);
            None
        }
    }
}

mod support;

#[cfg(test)]
#[path = "collection_intrinsic_specialization/branch_test.rs"]
mod branch_test;

pub(super) use support::list_element;
use support::*;
