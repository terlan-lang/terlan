//! Typed conversion of admitted named function values into owned closures.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::runtime::native_image::managed::encode_closure_allocation;
use crate::terlan_typeck::{
    CoreExpr, CoreFunction, CoreLetBinding, CoreParam, CorePattern, CoreType,
};

use super::{
    contains_process_yield, expr_calls_suspending, free_variables,
    infer_native_type_with_constructors, lower_expr_with_constructors, native_type,
    stable_export_id, NativeConstructorLayouts, NativeExpr, NativeFunction, NativeType,
};

mod suspension_entry;

/// Maximum number of immutable values owned by one generated closure.
const MAX_OWNED_CLOSURE_CAPTURES: usize = 64;

/// Maximum callable-producing clauses in one escaping closure branch.
const MAX_ESCAPING_CLOSURE_BRANCHES: usize = 64;

/// Maximum nested `Let`/`If` layers traversed while producing one closure.
const MAX_ESCAPING_CLOSURE_DEPTH: usize = 64;

/// Maximum lifted targets emitted by one closure-valued source function.
const MAX_ESCAPING_CLOSURE_TARGETS: usize = 64;

pub(super) struct ClosureLoweringEnvironment<'a> {
    pub(super) identities: &'a HashMap<(String, usize), usize>,
    pub(super) function_types: &'a HashMap<(String, usize), NativeType>,
    pub(super) constructors: &'a NativeConstructorLayouts,
    pub(super) suspending: &'a HashSet<(String, usize)>,
    pub(super) callable_shapes: &'a HashMap<(String, usize), NativeCallableShape>,
}

#[derive(Clone, Copy)]
pub(super) struct ClosureLexicalScope<'a> {
    pub(super) available: &'a HashMap<String, usize>,
    pub(super) available_types: &'a HashMap<String, NativeType>,
    pub(super) available_core_types: &'a HashMap<String, CoreType>,
}

#[derive(Clone, Copy)]
pub(super) struct ClosureOwner<'a> {
    pub(super) module: &'a str,
    pub(super) name: &'a str,
    pub(super) arity: usize,
}

/// Shares the ordinary continuation lowerer's profiles and image-wide identity set.
pub(super) struct ClosureYieldState<'a> {
    pub(super) environment: Option<super::control::YieldLoweringEnvironment<'a>>,
    pub(super) stable_ids: &'a mut HashSet<u64>,
    pub(super) continuations: Vec<super::NativeContinuation>,
    pub(super) lifted_ordinal: usize,
}

/// Lifts callable bodies with the same continuation semantics as named functions.
pub(super) fn lower_escaping_closure_with_yields(
    body: &CoreExpr,
    expected: Option<&CoreType>,
    scope: ClosureLexicalScope<'_>,
    environment: &ClosureLoweringEnvironment<'_>,
    owner: ClosureOwner<'_>,
    yields: &mut ClosureYieldState<'_>,
) -> Result<Option<(NativeExpr, Vec<NativeFunction>)>, String> {
    lower_escaping_closure_at(body, expected, scope, environment, owner, 0, yields)
}

/// Recursively lowers one closure-valued result while assigning deterministic
/// identities to every branch-local lifted target.
fn lower_escaping_closure_at(
    body: &CoreExpr,
    expected: Option<&CoreType>,
    scope: ClosureLexicalScope<'_>,
    environment: &ClosureLoweringEnvironment<'_>,
    owner: ClosureOwner<'_>,
    depth: usize,
    yields: &mut ClosureYieldState<'_>,
) -> Result<Option<(NativeExpr, Vec<NativeFunction>)>, String> {
    let ClosureLexicalScope {
        available,
        available_types,
        available_core_types,
    } = scope;
    let ClosureLoweringEnvironment {
        identities,
        function_types,
        constructors,
        suspending,
        callable_shapes,
    } = environment;
    let ClosureOwner {
        module,
        name: owner_name,
        arity: owner_arity,
    } = owner;
    if depth > MAX_ESCAPING_CLOSURE_DEPTH {
        return Err(format!(
            "error[native_ir.closure_depth_limit]: escaping closure nesting exceeds {MAX_ESCAPING_CLOSURE_DEPTH} layers"
        ));
    }
    if !matches!(expected, Some(CoreType::Arrow { .. })) {
        return Ok(None);
    }
    if yields.environment.is_some() {
        if let Some(lambda) = suspension_entry::reference(body, expected, available, suspending) {
            return lower_escaping_lambda_at(&lambda, expected, scope, environment, owner, yields)
                .map(|lowered| lowered.map(|(value, function)| (value, vec![function])));
        }
    }
    if let Some(reference) =
        lower_escaping_function_reference(body, expected, available, callable_shapes)?
    {
        return Ok(Some((reference, Vec::new())));
    }
    if let Some(expected_native) =
        expected.and_then(|ty| native_type(Some(ty), &ty.contract_text()))
    {
        if !contains_process_yield(body)
            && !expr_calls_suspending(body, suspending)
            && !super::structured_case::contains_case(body)
            && infer_native_type_with_constructors(
                body,
                available_types,
                function_types,
                constructors,
            ) == Some(expected_native)
        {
            return lower_expr_with_constructors(
                body,
                available,
                available_types,
                identities,
                function_types,
                constructors,
            )
            .map(|body| Some((body, Vec::new())));
        }
    }
    let CoreExpr::Let {
        bindings,
        body: nested,
    } = body
    else {
        if let CoreExpr::If { clauses } = body {
            if clauses.is_empty() {
                return Err(
                    "error[native_ir.closure_branch]: escaping closure branch set is empty"
                        .to_string(),
                );
            }
            if clauses.len() > MAX_ESCAPING_CLOSURE_BRANCHES {
                return Err(format!(
                    "error[native_ir.closure_branch_limit]: escaping closure branch has {} clauses; limit is {MAX_ESCAPING_CLOSURE_BRANCHES}",
                    clauses.len()
                ));
            }
            let mut lowered_clauses = Vec::with_capacity(clauses.len());
            let mut lifted = Vec::new();
            for clause in clauses {
                if contains_process_yield(&clause.condition)
                    || expr_calls_suspending(&clause.condition, suspending)
                {
                    return Err(
                        "error[native_ir.closure_branch_suspension]: escaping closure branch condition cannot suspend"
                            .to_string(),
                    );
                }
                let condition = lower_expr_with_constructors(
                    &clause.condition,
                    available,
                    available_types,
                    identities,
                    function_types,
                    constructors,
                )?;
                let Some((branch, mut branch_lifted)) = lower_escaping_closure_at(
                    &clause.body,
                    expected,
                    ClosureLexicalScope {
                        available,
                        available_types,
                        available_core_types,
                    },
                    environment,
                    ClosureOwner {
                        module,
                        name: owner_name,
                        arity: owner_arity,
                    },
                    depth.saturating_add(1),
                    yields,
                )?
                else {
                    return Err(
                        "error[native_ir.closure_branch]: every escaping closure branch must produce a callable value"
                            .to_string(),
                    );
                };
                lowered_clauses.push((condition, branch));
                lifted.append(&mut branch_lifted);
            }
            return Ok(Some((
                NativeExpr::If {
                    clauses: lowered_clauses,
                },
                lifted,
            )));
        }
        return lower_escaping_lambda_at(
            body,
            expected,
            ClosureLexicalScope {
                available,
                available_types,
                available_core_types,
            },
            environment,
            ClosureOwner {
                module,
                name: owner_name,
                arity: owner_arity,
            },
            yields,
        )
        .map(|lowered| lowered.map(|(maker, lifted)| (maker, vec![lifted])));
    };
    let mut slots = available.clone();
    let mut types = available_types.clone();
    let mut core_types = available_core_types.clone();
    let mut next_slot = slots
        .values()
        .copied()
        .max()
        .map_or(0, |slot| slot.saturating_add(1));
    let mut lowered = Vec::with_capacity(bindings.len());
    let empty_function_core_types = HashMap::new();
    let function_core_types = yields
        .environment
        .map_or(&empty_function_core_types, |env| env.function_core_types);
    for CoreLetBinding { pattern, value } in bindings {
        let CorePattern::Var(name) = pattern else {
            return Err(
                "error[native_ir.closure_prefix_pattern]: escaping closure prefix requires variable bindings"
                    .to_string(),
            );
        };
        if contains_process_yield(value) || expr_calls_suspending(value, suspending) {
            return Err(
                "error[native_ir.closure_prefix_suspension]: escaping closure prefix cannot suspend"
                    .to_string(),
            );
        }
        let ty = infer_native_type_with_constructors(value, &types, function_types, constructors)
            .ok_or_else(|| {
            format!("error[native_ir.closure_prefix_type]: cannot infer lexical binding `{name}`")
        })?;
        lowered.push(super::structured_case::lower_lexical_expr(
            value,
            &slots,
            &types,
            &core_types,
            super::structured_case::StructuredCaseEnvironment {
                functions: identities,
                function_types,
                function_core_types,
                constructors,
            },
        )?);
        let core_type =
            super::structured_case::core_expr_type(value, &core_types, function_core_types);
        core_types.remove(name);
        if let Some(core_type) = core_type {
            core_types.insert(name.clone(), core_type);
        }
        slots.insert(name.clone(), next_slot);
        types.insert(name.clone(), ty);
        next_slot = next_slot.saturating_add(1);
    }
    let Some((maker, lifted)) = lower_escaping_closure_at(
        nested,
        expected,
        ClosureLexicalScope {
            available: &slots,
            available_types: &types,
            available_core_types: &core_types,
        },
        environment,
        ClosureOwner {
            module,
            name: owner_name,
            arity: owner_arity,
        },
        depth.saturating_add(1),
        yields,
    )?
    else {
        return Ok(None);
    };
    Ok(Some((
        if lowered.is_empty() {
            maker
        } else {
            NativeExpr::Let {
                bindings: lowered,
                body: Box::new(maker),
            }
        },
        lifted,
    )))
}

/// Closed-world native target shape used while lowering escaping references.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct NativeCallableShape {
    pub(super) id: u64,
    pub(super) parameters: Vec<NativeType>,
    pub(super) result: NativeType,
}

/// Lowers one whole-result named function value into a zero-capture closure.
pub(super) fn lower_escaping_function_reference(
    body: &CoreExpr,
    expected: Option<&CoreType>,
    params: &HashMap<String, usize>,
    callable_shapes: &HashMap<(String, usize), NativeCallableShape>,
) -> Result<Option<NativeExpr>, String> {
    let Some(CoreType::Arrow {
        params: expected_params,
        return_type,
    }) = expected
    else {
        return Ok(None);
    };
    let expected_params = expected_params
        .iter()
        .map(|ty| native_type(Some(ty), &ty.contract_text()))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            "error[native_ir.closure_signature]: function value has unsupported parameters"
                .to_string()
        })?;
    let expected_result =
        native_type(Some(return_type), &return_type.contract_text()).ok_or_else(|| {
            "error[native_ir.closure_signature]: function value has unsupported result".to_string()
        })?;
    let arity = expected_params.len();
    let identity = match body {
        CoreExpr::RemoteFunRef {
            module,
            function,
            arity: declared_arity,
        } if *declared_arity == arity => (format!("{module}.{function}"), arity),
        CoreExpr::Var(name) if !params.contains_key(name) => (name.clone(), arity),
        _ => return Ok(None),
    };
    let target = callable_shapes.get(&identity).ok_or_else(|| {
        format!(
            "error[native_ir.function_value_target]: `{}/{}` is not an admitted native callable",
            identity.0, identity.1
        )
    })?;
    if target.parameters != expected_params || target.result != expected_result {
        return Err(format!(
            "error[native_ir.function_value_abi]: `{}/{}` does not match its declared closure signature; expected `({expected_params:?}) -> {expected_result:?}`, found `({:?}) -> {:?}`",
            identity.0, identity.1, target.parameters, target.result
        ));
    }
    let encoded = encode_closure_allocation(target.id)
        .map_err(|error| format!("error[native_ir.closure_allocation]: {error}"))?;
    Ok(Some(NativeExpr::MakeClosure {
        encoded: Arc::from(encoded),
        captures: Vec::new(),
    }))
}

/// Closure-converts one lambda by lifting its body and snapshotting the typed
/// lexical values that it references.
#[cfg(test)]
pub(super) fn lower_escaping_lambda(
    body: &CoreExpr,
    expected: Option<&CoreType>,
    scope: ClosureLexicalScope<'_>,
    environment: &ClosureLoweringEnvironment<'_>,
    owner: ClosureOwner<'_>,
) -> Result<Option<(NativeExpr, NativeFunction)>, String> {
    lower_escaping_lambda_at(
        body,
        expected,
        scope,
        environment,
        owner,
        &mut ClosureYieldState {
            environment: None,
            stable_ids: &mut HashSet::new(),
            continuations: Vec::new(),
            lifted_ordinal: 0,
        },
    )
}

/// Lifts one lambda at the next deterministic identity within its owner.
fn lower_escaping_lambda_at(
    body: &CoreExpr,
    expected: Option<&CoreType>,
    scope: ClosureLexicalScope<'_>,
    environment: &ClosureLoweringEnvironment<'_>,
    owner: ClosureOwner<'_>,
    yields: &mut ClosureYieldState<'_>,
) -> Result<Option<(NativeExpr, NativeFunction)>, String> {
    let ClosureLexicalScope {
        available,
        available_types,
        available_core_types,
    } = scope;
    let ClosureLoweringEnvironment {
        identities,
        function_types,
        constructors,
        suspending,
        ..
    } = environment;
    let ClosureOwner {
        module,
        name: owner_name,
        arity: owner_arity,
    } = owner;
    let (
        CoreExpr::Lam {
            params: lambda_patterns,
            body: lambda_body,
            ..
        },
        Some(CoreType::Arrow {
            params: expected_params,
            return_type,
        }),
    ) = (body, expected)
    else {
        return Ok(None);
    };
    if yields.lifted_ordinal >= MAX_ESCAPING_CLOSURE_TARGETS {
        return Err(format!(
            "error[native_ir.closure_target_limit]: escaping closure emits more than {MAX_ESCAPING_CLOSURE_TARGETS} lifted targets"
        ));
    }
    if lambda_patterns.len() != expected_params.len() {
        return Err(format!(
            "error[native_ir.closure_arity]: escaping lambda declares {} parameters but its type requires {}",
            lambda_patterns.len(),
            expected_params.len()
        ));
    }
    let lambda_names = lambda_patterns
        .iter()
        .map(|pattern| match pattern {
            CorePattern::Var(name) => Ok(name.clone()),
            _ => Err(
                "error[native_ir.closure_parameter]: escaping lambda parameters must be variables"
                    .to_string(),
            ),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let lambda_types = expected_params
        .iter()
        .map(|ty| native_type(Some(ty), &ty.contract_text()))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            "error[native_ir.closure_signature]: escaping lambda has unsupported parameters"
                .to_string()
        })?;
    let result_type =
        native_type(Some(return_type), &return_type.contract_text()).ok_or_else(|| {
            "error[native_ir.closure_signature]: escaping lambda has an unsupported result"
                .to_string()
        })?;
    let suspending_tail = closure_tail_call(lambda_body).is_some_and(|(function, args)| {
        suspending.contains(&(function.clone(), args.len()))
            && super::application_calls::arguments_are_non_suspending(args, suspending)
    });
    let needs_control = contains_process_yield(lambda_body)
        || (expr_calls_suspending(lambda_body, suspending) && !suspending_tail);
    let scheduler_entry = yields.environment.is_some() && (needs_control || suspending_tail);
    let needs_control = needs_control || scheduler_entry;
    if needs_control && yields.environment.is_none() {
        return Err(
            "error[native_ir.closure_suspension]: escaping lambda requires suspending indirect-call lowering"
                .to_string(),
        );
    }

    let lambda_bound = lambda_names.iter().cloned().collect::<HashSet<_>>();
    let mut capture_names = free_variables(lambda_body)
        .into_iter()
        .filter(|name| !lambda_bound.contains(name))
        .collect::<Vec<_>>();
    capture_names.sort();
    if capture_names.len() > MAX_OWNED_CLOSURE_CAPTURES {
        return Err(format!(
            "error[native_ir.closure_capture_limit]: escaping lambda captures {} values; limit is {MAX_OWNED_CLOSURE_CAPTURES}",
            capture_names.len()
        ));
    }
    let capture_types = capture_names
        .iter()
        .map(|name| {
            available_types.get(name).copied().ok_or_else(|| {
                format!("error[native_ir.closure_capture]: `{name}` is not a typed lexical value")
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let capture_values = capture_names
        .iter()
        .map(|name| {
            available
                .get(name)
                .copied()
                .map(NativeExpr::Param)
                .ok_or_else(|| {
                    format!("error[native_ir.closure_capture]: `{name}` has no lexical value slot")
                })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut lifted_names = capture_names;
    lifted_names.extend(lambda_names.iter().cloned());
    let mut lifted_types = capture_types.clone();
    lifted_types.extend(lambda_types);
    let lifted_params = lifted_names
        .iter()
        .enumerate()
        .map(|(index, name)| (name.clone(), index))
        .collect::<HashMap<_, _>>();
    let lifted_param_types = lifted_names
        .iter()
        .cloned()
        .zip(lifted_types.iter().copied())
        .collect::<HashMap<_, _>>();
    let inferred_result = infer_native_type_with_constructors(
        lambda_body,
        &lifted_param_types,
        function_types,
        constructors,
    );
    if inferred_result.is_some_and(|inferred| inferred != result_type) {
        return Err(
            "error[native_ir.closure_result]: escaping lambda body does not match its declared result"
                .to_string(),
        );
    }
    if inferred_result.is_none() && !super::expr_is_native_control(lambda_body) {
        return Err(
            "error[native_ir.closure_result]: cannot infer escaping lambda result".to_string(),
        );
    }
    let closure_contract = CoreFunction {
        receiver_method: false,
        receiver_mutable: false,
        receiver_command: false,
        trait_method: None,
        source: None,
        name: format!("$closure_contract_{owner_name}_{owner_arity}"),
        arity: lambda_names.len(),
        public: false,
        generic_params: Vec::new(),
        generic_bounds: Vec::new(),
        native_operation: None,
        params: lambda_names
            .iter()
            .cloned()
            .zip(expected_params.iter().cloned())
            .map(|(name, ty)| CoreParam {
                name,
                ty: ty.contract_text(),
                core_ty: Some(ty),
            })
            .collect(),
        return_type: return_type.contract_text(),
        core_return_type: Some(return_type.as_ref().clone()),
        clauses: Vec::new(),
    };
    let ordinal = yields.lifted_ordinal;
    yields.lifted_ordinal = ordinal.saturating_add(1);
    let lifted_name = format!("$closure_{owner_name}_{owner_arity}_{ordinal}");
    let structured = if needs_control {
        None
    } else {
        super::structured_case::lower_structured_case(
            lambda_body,
            &closure_contract,
            &lifted_params,
            &lifted_param_types,
            super::structured_case::StructuredCaseEnvironment {
                functions: identities,
                function_types,
                function_core_types: &HashMap::new(),
                constructors,
            },
        )?
    };
    let lifted_body = if needs_control {
        let mut core_types =
            super::expression::core_types_from_native(&lifted_param_types, constructors);
        // Native managed references describe storage, not a callback's checked
        // signature. Preserve lexical contracts before adding lambda parameters,
        // whose names may shadow captured outer bindings.
        core_types.extend(lifted_names.iter().filter_map(|name| {
            available_core_types
                .get(name)
                .cloned()
                .map(|ty| (name.clone(), ty))
        }));
        core_types.extend(
            lambda_names
                .iter()
                .cloned()
                .zip(expected_params.iter().cloned()),
        );
        let environment = super::control::YieldLoweringEnvironment {
            function: &lifted_name,
            arity: lifted_types.len(),
            return_type: result_type,
            ..yields
                .environment
                .expect("checked closure continuation environment")
        };
        let scheduled;
        let body = if scheduler_entry {
            // A suspending owned callback enters through a precise-root VM
            // continuation, so nested indirect calls cannot accumulate native
            // frames behind the fixed indirect transition buffer.
            scheduled = CoreExpr::Let {
                bindings: vec![crate::terlan_typeck::CoreLetBinding {
                    pattern: CorePattern::Wildcard,
                    value: CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall {
                        id: crate::terlan_typeck::CoreIntrinsicId::Primitive(
                            crate::terlan_typeck::CorePrimitiveIntrinsic::VmProcessYield,
                        ),
                        args: Vec::new(),
                        return_type: CoreType::Named("Unit".to_string()),
                        effects: crate::terlan_typeck::CoreEffectSet {
                            effects: vec!["vm_effect_execution".to_string()],
                        },
                        span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
                    }),
                }],
                body: lambda_body.clone(),
            };
            &scheduled
        } else {
            lambda_body
        };
        let (body, mut continuations) = super::control::lower_expr_with_yields(
            body,
            super::control::YieldLoweringScope {
                param_names: &lifted_names,
                params: &lifted_params,
                param_types: &lifted_param_types,
                param_core_types: &core_types,
                completion: None,
            },
            &environment,
            &mut super::control::YieldLoweringState {
                ordinal: &mut 0,
                stable_ids: yields.stable_ids,
            },
        )?;
        for continuation in &mut continuations {
            continuation.source_function = owner_name.to_string();
            continuation.source_arity = owner_arity;
        }
        yields.continuations.append(&mut continuations);
        body
    } else if suspending_tail {
        let (function, args) =
            closure_tail_call(lambda_body).expect("suspending tail call was established");
        let target = identities
            .get(&(function.clone(), args.len()))
            .copied()
            .ok_or_else(|| {
                format!(
                    "error[native_ir.closure_tail_target]: `{function}/{}` is absent",
                    args.len()
                )
            })?;
        NativeExpr::TailCall {
            function: target,
            args: args
                .iter()
                .map(|argument| {
                    lower_expr_with_constructors(
                        argument,
                        &lifted_params,
                        &lifted_param_types,
                        identities,
                        function_types,
                        constructors,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?,
            yield_continuation_id: None,
        }
    } else if let Some(body) = structured {
        body
    } else {
        lower_expr_with_constructors(
            lambda_body,
            &lifted_params,
            &lifted_param_types,
            identities,
            function_types,
            constructors,
        )?
    };
    let lifted_id = stable_export_id(module, &lifted_name, lifted_types.len());
    let encoded = encode_closure_allocation(lifted_id)
        .map_err(|error| format!("error[native_ir.closure_allocation]: {error}"))?;
    Ok(Some((
        NativeExpr::MakeClosure {
            encoded: Arc::from(encoded),
            captures: capture_values,
        },
        NativeFunction {
            export_id: lifted_id,
            name: lifted_name,
            public: false,
            arity: lifted_types.len(),
            source_module: module.to_string(),
            source_function: owner_name.to_string(),
            source_arity: owner_arity,
            callable_captures: capture_types,
            params: lifted_types,
            return_type: result_type,
            body: lifted_body,
        },
    )))
}

fn closure_tail_call(expr: &CoreExpr) -> Option<(&String, &Vec<CoreExpr>)> {
    match expr {
        CoreExpr::Call { function, args, .. } => Some((function, args)),
        CoreExpr::Cast { expr, .. } => closure_tail_call(expr),
        _ => None,
    }
}
