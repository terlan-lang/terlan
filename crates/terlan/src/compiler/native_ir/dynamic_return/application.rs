//! Close abstract return types using already resolved callable results.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::terlan_typeck::{CoreModule, CoreType};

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

/// Keep standalone exports subject to ABI admission. In an application a
/// public source helper can also have direct callers with concrete inputs.
/// Only those calls can justify private storage specializations.
fn called_open_exports(cores: &[CoreModule]) -> HashSet<(String, usize)> {
    let mut names = HashSet::new();
    let mut calls = HashSet::new();
    for core in cores {
        for function in &core.functions {
            if function.public
                && function.generic_params.is_empty()
                && function.native_operation.is_none()
                && !function.receiver_method
                && function.trait_method.is_none()
                && function.params.iter().any(|p| {
                    matches!(
                        p.core_ty,
                        Some(CoreType::Term | CoreType::Dynamic | CoreType::Number)
                    )
                })
            {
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
                super::super::application::dynamic_targets::walk_calls(expr, &mut |name, args| {
                    let short = name.rsplit('.').next().unwrap_or(name);
                    if !names.contains(&(short, args.len())) {
                        return;
                    }
                    let qualified = if name.contains('.') {
                        name.to_owned()
                    } else {
                        format!("{}.{name}", core.module)
                    };
                    calls.insert((qualified, args.len()));
                });
            }
        }
    }
    calls
}

/// Open value parameters have no single native calling convention. Give
/// each independent input a private storage parameter, then let the ordinary
/// bounded monomorphizer instantiate it from checked calls. The result is
/// recovered from the specialized body, never guessed from the first input.
///
/// Generic functions and trait methods already specialize at checked calls.
/// Keep their source binders and dispatch identity intact when adding storage
/// parameters. Concrete exports and native bindings keep their declared ABI.
pub(in crate::compiler::native_ir) fn specialize_open_inputs(cores: &mut [CoreModule]) {
    let called = called_open_exports(cores);
    for core in cores {
        for function in &mut core.functions {
            if function.source.is_none()
                || function.native_operation.is_some()
                || function.clauses.is_empty()
            {
                continue;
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
            for (index, parameter) in function.params.iter_mut().enumerate() {
                if !matches!(
                    parameter.core_ty,
                    Some(CoreType::Number | CoreType::Term | CoreType::Dynamic)
                ) {
                    continue;
                }
                let name = format!("{INPUT_PREFIX}{index}");
                parameter.core_ty = Some(CoreType::Named(name.clone()));
                parameter.ty.clone_from(&name);
                function.generic_params.push(name);
            }
        }
    }
}

/// Retains only unambiguous results for an exact resolved name and arity.
fn results(cores: &[CoreModule]) -> Results {
    let mut results = HashMap::<_, Option<Arc<CoreType>>>::new();
    for core in cores {
        for function in &core.functions {
            let result = super::inferred_dynamic_return_type(function)
                .or_else(|| function.core_return_type.clone())
                .filter(|ty| !open_result(ty))
                .map(Arc::new);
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
    loop {
        if !cores
            .iter()
            .flat_map(|core| &core.functions)
            .any(|function| {
                function.core_return_type.as_ref().is_some_and(open_result)
                    && super::inferred_dynamic_return_type(function).is_none()
            })
        {
            break;
        }
        let results = results(cores);
        let mut changed = false;
        for core in cores.iter_mut() {
            if !core.functions.iter().any(|function| {
                function.core_return_type.as_ref().is_some_and(open_result)
                    && super::inferred_dynamic_return_type(function).is_none()
            }) {
                continue;
            }
            let mut visible = results.clone();
            for function in &core.functions {
                let key = (format!("{}.{}", core.module, function.name), function.arity);
                if let Some(result) = results.get(&key) {
                    visible.insert((function.name.clone(), function.arity), result.clone());
                }
            }
            for function in &mut core.functions {
                if !function.core_return_type.as_ref().is_some_and(open_result)
                    || super::inferred_dynamic_return_type(function).is_some()
                {
                    continue;
                }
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
                        .filter(|ty| !open_result(ty))
                else {
                    continue;
                };
                if matches!(function.core_return_type, Some(CoreType::Number))
                    && !matches!(result, CoreType::Int | CoreType::Float)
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
