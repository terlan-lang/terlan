//! Close abstract return types using already resolved callable results.

use super::super::generic_specialization::CallableTemplates;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::terlan_typeck::{CoreExpr, CoreFunction, CoreModule, CoreType};

type Results = super::super::NativeFunctionCoreTypes;

fn open_result(ty: &CoreType) -> bool {
    matches!(ty, CoreType::Dynamic | CoreType::Number | CoreType::Term)
        || matches!(ty, CoreType::Named(name) if name == "Dynamic")
}

const INPUT_PREFIX: &str = "$native_input_";

/// Storage parameters follow source binders and cannot be supplied by callers.
pub(in crate::compiler::native_ir) fn declared_parameters(parameters: &[String]) -> &[String] {
    let count = parameters
        .iter()
        .take_while(|name| !name.starts_with(INPUT_PREFIX))
        .count();
    &parameters[..count]
}

/// Only value slots participate in storage inference. A callback has its
/// own calling convention. Transparent constructors keep their tags and
/// order while their payloads specialize just like ordinary tuple fields.
/// Untagged unions and nominal layouts keep their original identity.
fn open_storage(ty: &CoreType) -> bool {
    use crate::terlan_typeck::CoreTupleTypeElem;
    match ty {
        CoreType::Union(arms) => {
            arms.iter().any(open_storage)
                && arms
                    .iter()
                    .all(super::super::structured_case::is_tagged_variant)
        }
        CoreType::List(item) => open_storage(item),
        CoreType::Apply { args, .. } => args.iter().any(open_storage),
        CoreType::Map(fields) => fields.iter().any(|field| open_storage(&field.value)),
        CoreType::Tuple(items) => items.iter().any(|item| match item {
            CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => open_storage(ty),
        }),
        _ => open_result(ty),
    }
}

fn open_input(function: &CoreFunction) -> bool {
    function
        .params
        .iter()
        .any(|p| p.core_ty.as_ref().is_some_and(open_storage))
}

/// A type argument is shared by all elements of a list, but two open tuple
/// positions are independent. Retain the checked container and every closed
/// argument while assigning one private binder to each open position.
fn storage_pattern(
    ty: &CoreType,
    binders: &mut Vec<String>,
    domains: &mut HashMap<String, CoreType>,
) -> CoreType {
    if open_result(ty) {
        let name = format!("{INPUT_PREFIX}{}", binders.len());
        domains.insert(name.clone(), ty.clone());
        binders.push(name.clone());
        return CoreType::Named(name);
    }
    ty.map_children(|child| {
        if open_storage(child) {
            storage_pattern(child, binders, domains)
        } else {
            child.clone()
        }
    })
}

/// Only an unambiguous declaration can be substituted for an alias.
/// Receiver dispatch and user generics keep their own resolution paths.
fn open_alias_targets(cores: &[CoreModule]) -> HashMap<String, usize> {
    let mut targets = HashMap::new();
    for core in cores {
        let mut seen = HashSet::new();
        for function in &core.functions {
            if !seen.insert(&function.name) {
                targets.remove(&format!("{}.{}", core.module, function.name));
            } else if function.source.is_some()
                && function.native_operation.is_none()
                && !function.clauses.is_empty()
                && function.generic_params.is_empty()
                && !function.receiver_method
                && function.trait_method.is_none()
                && open_input(function)
            {
                targets.insert(format!("{}.{}", core.module, function.name), function.arity);
            }
        }
    }
    targets
}

/// Keep standalone exports subject to ABI admission. In an application a
/// public source helper can also have direct callers with concrete inputs.
/// Only those calls can justify private storage specializations.
fn called_open_functions(cores: &[CoreModule]) -> HashSet<(String, usize)> {
    let mut names = HashSet::new();
    let mut calls = HashSet::new();
    for core in cores {
        for function in &core.functions {
            let open_export = function.public
                && function.generic_params.is_empty()
                && !function.receiver_method
                && function.trait_method.is_none()
                && open_input(function);
            let open_return = matches!(
                function.core_return_type,
                Some(CoreType::Dynamic | CoreType::Term)
            );
            if function.native_operation.is_none() && (open_export || open_return) {
                names.insert((function.name.as_str(), function.arity));
            }
        }
    }
    if names.is_empty() {
        return calls;
    }
    for core in cores {
        for clause in core.functions.iter().flat_map(|function| &function.clauses) {
            let guard = clause
                .guard
                .as_ref()
                .and_then(|guard| guard.core_expr.as_ref());
            for expr in guard.into_iter().chain(clause.body.core_expr.as_ref()) {
                super::super::application::dynamic_targets::walk_expressions(expr, &mut |value| {
                    let (name, arity) = match value {
                        CoreExpr::Call { function, args, .. } => (function, args.len()),
                        CoreExpr::RemoteFunRef {
                            module,
                            function,
                            arity,
                        } => {
                            if names.contains(&(function.as_str(), *arity)) {
                                calls.insert((format!("{module}.{function}"), *arity));
                            }
                            return;
                        }
                        _ => return,
                    };
                    let short = name.rsplit('.').next().unwrap_or(name);
                    if !names.contains(&(short, arity)) {
                        return;
                    }
                    let qualified = if name.contains('.') {
                        name.to_owned()
                    } else {
                        format!("{}.{name}", core.module)
                    };
                    calls.insert((qualified, arity));
                });
            }
        }
    }
    calls
}

/// A literal empty list has no element witness. Keep the checked
/// domain on its layout just like an explicit generic specialization.
fn close_empty_list_result(function: &mut CoreFunction) {
    let Some(CoreType::List(element)) = &function.core_return_type else {
        return;
    };
    let Some(storage) = super::scalar_storage(element) else {
        return;
    };
    let [clause] = function.clauses.as_mut_slice() else {
        return;
    };
    let Some(body) = clause.body.core_expr.as_mut() else {
        return;
    };
    if super::super::empty_list_values::is_literal(body) {
        let result = CoreType::List(Box::new(storage));
        *body = CoreExpr::Cast {
            expr: Box::new(CoreExpr::List(Vec::new())),
            target_type: result.clone(),
        };
        function.return_type = result.contract_text();
        function.core_return_type = Some(result);
    }
}

/// Open value parameters have no single native calling convention. Give
/// each independent input a private storage parameter, then let the ordinary
/// bounded monomorphizer instantiate it from checked calls. The result is
/// recovered from the specialized body, never guessed from the first input.
///
/// Generic functions and trait methods already specialize at checked calls.
/// Keep their source binders and dispatch identity intact when adding storage
/// parameters. Concrete exports and native bindings keep their declared ABI.
pub(in crate::compiler::native_ir) fn specialize_open_inputs(
    cores: &mut [CoreModule],
    declarations: &CallableTemplates,
) {
    let targets = open_alias_targets(cores);
    super::super::static_callable::resolve_open_aliases(cores, &targets);
    let called = called_open_functions(cores);
    for core in cores {
        for function in &mut core.functions {
            if function.source.is_none()
                || function.native_operation.is_some()
                || function.clauses.is_empty()
            {
                continue;
            }
            close_empty_list_result(function);
            // A checked open result can have a different scalar tag at each
            // producer. Keep a common storage type across calls, even when
            // a single body proves a more specific type in isolation.
            if let (Some(storage), [clause]) = (
                function
                    .core_return_type
                    .as_ref()
                    .and_then(super::scalar_storage),
                function.clauses.as_mut_slice(),
            ) {
                if let Some(body) = &mut clause.body.core_expr {
                    if let Some(ty) = super::infer_expression_type(body, &HashMap::new())
                        .filter(|ty| super::super::NativeType::from_core(ty).is_some())
                    {
                        // An entry with no caller must keep its recovered scalar ABI.
                        let result = if super::SCALARS.contains(&ty)
                            && called.contains(&(
                                format!("{}.{}", core.module, function.name),
                                function.arity,
                            )) {
                            *body = super::super::case_lowering::contextualize_control_result(
                                std::mem::replace(body, CoreExpr::Int(0)),
                                &storage,
                            );
                            storage
                        } else {
                            ty
                        };
                        function.return_type = result.contract_text();
                        function.core_return_type = Some(result);
                    }
                }
            }
            let trait_receiver = function
                .trait_method
                .as_ref()
                .is_some_and(|id| id.has_receiver);
            if function.generic_params.is_empty() && !trait_receiver {
                if function.receiver_method || function.trait_method.is_some() {
                    continue;
                }
                if function.public {
                    if called.is_empty() {
                        continue;
                    }
                    let identity = (format!("{}.{}", core.module, function.name), function.arity);
                    if !called.contains(&identity) {
                        continue;
                    }
                }
            }
            if let Some(method) = function.trait_method.as_mut().filter(|id| id.has_receiver) {
                if let Some(receiver) = function
                    .params
                    .first()
                    .and_then(|p| p.core_ty.as_ref())
                    .filter(|ty| open_storage(ty))
                {
                    method
                        .receiver_domain
                        .get_or_insert_with(|| receiver.clone());
                }
            }
            let mut domains = HashMap::new();
            for parameter in &mut function.params {
                let Some(ty) = parameter.core_ty.as_ref().filter(|ty| open_storage(ty)) else {
                    continue;
                };
                let pattern = storage_pattern(ty, &mut function.generic_params, &mut domains);
                parameter.ty = pattern.contract_text();
                parameter.core_ty = Some(pattern);
            }
            if !domains.is_empty() {
                retain_return_bindings(function, &domains, declarations, &core.module);
            }
        }
    }
}

/// A wrapped return can carry storage parameters introduced for its inputs.
/// Only the body can establish which input supplies each position. Replacing
/// every synthetic parameter with its original domain must reproduce the
/// complete declared result, including owners, labels and type arguments.
fn retain_return_bindings(
    function: &mut CoreFunction,
    domains: &HashMap<String, CoreType>,
    declarations: &CallableTemplates,
    module: &str,
) {
    let Some(declared) = function.core_return_type.as_ref() else {
        return;
    };
    if open_result(declared) || !open_storage(declared) {
        return;
    }
    let [clause] = function.clauses.as_slice() else {
        return;
    };
    let Some(body) = &clause.body.core_expr else {
        return;
    };
    let locals = function
        .params
        .iter()
        .filter_map(|p| Some((p.name.clone(), p.core_ty.clone()?)))
        .collect();
    let Some(inferred) = super::infer_with_fields(body, &locals, Some((declarations, module)))
    else {
        return;
    };
    if inferred != *declared && restore_domains(&inferred, domains) == *declared {
        function.return_type = inferred.contract_text();
        function.core_return_type = Some(inferred);
    }
}

fn restore_domains(ty: &CoreType, domains: &HashMap<String, CoreType>) -> CoreType {
    if let CoreType::Named(name) = ty {
        if let Some(domain) = domains.get(name) {
            return domain.clone();
        }
    }
    ty.map_children(|child| restore_domains(child, domains))
}

/// Retains only unambiguous results for an exact resolved name and arity.
pub(in crate::compiler::native_ir) fn callable_results(
    cores: &[CoreModule],
    result_of: impl Fn(&CoreFunction) -> Option<CoreType>,
) -> Results {
    let mut results = HashMap::<_, Option<Arc<CoreType>>>::new();
    for core in cores {
        for function in &core.functions {
            let result = result_of(function).map(Arc::new);
            let key = (format!("{}.{}", core.module, function.name), function.arity);
            results
                .entry(key)
                .and_modify(|prior| {
                    if *prior != result {
                        *prior = None;
                    }
                })
                .or_insert(result);
        }
    }
    results
        .into_iter()
        .filter_map(|(key, result)| result.map(|result| (key, result)))
        .collect()
}

pub(in crate::compiler::native_ir) fn visible_results(
    core: &CoreModule,
    results: &Results,
) -> Results {
    let mut visible = results.clone();
    for function in &core.functions {
        let key = (format!("{}.{}", core.module, function.name), function.arity);
        if let Some(result) = results.get(&key) {
            visible.insert((function.name.clone(), function.arity), result.clone());
        }
    }
    visible
}

/// A named callback can forward an already boxed result through several
/// modules. Specialization needs that storage evidence before cloning a
/// consumer. Only accept the exact witness for the declared open domain.
pub(in crate::compiler::native_ir) fn propagate_scalar_returns(cores: &mut [CoreModule]) {
    resolve_returns(cores, ReturnPhase::BeforeSpecialization);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReturnPhase {
    BeforeSpecialization,
    Final,
}

/// Closes the normalized application's result without modifying checked source.
///
/// Run after call and case normalization. Function lowering already uses this
/// call-aware recovery; admission and managed-layout assembly must see the same
/// result. The application operates on cloned CoreIR; its checked inputs and
/// source interfaces retain their declared result. Do not wrap a control
/// body in a cast: that obscures structured cases and suspension boundaries.
/// Each successful step closes a previously unresolved boundary, so the
/// fixed point terminates even when unresolved dynamic calls form a cycle.
pub(in crate::compiler::native_ir) fn close_application_returns(cores: &mut [CoreModule]) {
    resolve_returns(cores, ReturnPhase::Final);
}

fn resolve_returns(cores: &mut [CoreModule], phase: ReturnPhase) {
    // Number already has a closed tagged ABI. A literal body may have a
    // narrower scalar tag, but consumers and escaping references still
    // require the declared result even when the producer has no direct calls.
    let unresolved = |ty: &CoreType| open_result(ty) && *ty != CoreType::Number;
    let pending = |function: &CoreFunction| {
        function.core_return_type.as_ref().is_some_and(unresolved)
            && (phase == ReturnPhase::Final || function.generic_params.is_empty())
            && super::inferred_dynamic_return_type(function).is_none()
    };
    while cores.iter().flat_map(|core| &core.functions).any(pending) {
        let results = callable_results(cores, |function| {
            if phase == ReturnPhase::BeforeSpecialization {
                function
                    .core_return_type
                    .clone()
                    .filter(super::is_scalar_storage)
            } else {
                super::inferred_dynamic_return_type(function)
                    .or_else(|| function.core_return_type.clone())
                    .filter(|ty| !unresolved(ty))
            }
        });
        let mut changed = false;
        for core in cores.iter_mut() {
            if !core.functions.iter().any(pending) {
                continue;
            }
            let visible = visible_results(core, &results);
            for function in core.functions.iter_mut().filter(|f| pending(f)) {
                let [clause] = function.clauses.as_mut_slice() else {
                    continue;
                };
                let Some(body) = clause.body.core_expr.as_mut() else {
                    continue;
                };
                let variables = function
                    .params
                    .iter()
                    .filter_map(|parameter| {
                        parameter
                            .core_ty
                            .clone()
                            .map(|ty| (parameter.name.clone(), ty))
                    })
                    .collect();
                let Some(result) =
                    super::super::structured_case::core_expr_type(body, &variables, &visible)
                        .filter(|ty| !unresolved(ty))
                else {
                    continue;
                };
                if phase == ReturnPhase::BeforeSpecialization
                    && function
                        .core_return_type
                        .as_ref()
                        .and_then(super::scalar_storage)
                        .as_ref()
                        != Some(&result)
                {
                    continue;
                }
                function.return_type = result.contract_text();
                function.core_return_type = Some(result);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}
