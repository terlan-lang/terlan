//! Join-continuation lowering for suspending lexical binding values.

use crate::terlan_typeck::{CoreExpr, CoreLetBinding, CorePattern};

use super::*;

/// Lower a prefix under the same checked type that later field projections
/// and continuation captures will see. Recover it before binding the new name
/// so a shadowing initializer still resolves its outer value.
pub(super) fn lower_prefix_value(
    expr: &CoreExpr,
    core: Option<&CoreType>,
    vars: &HashMap<String, usize>,
    types: &HashMap<String, NativeType>,
    core_types: &HashMap<String, CoreType>,
    environment: &YieldLoweringEnvironment<'_>,
) -> Result<NativeExpr, String> {
    use super::super::structured_case::{
        lower_lexical_expr, lower_lexical_expr_as, StructuredCaseEnvironment,
    };
    let scope = StructuredCaseEnvironment {
        functions: environment.functions,
        function_types: environment.function_types,
        function_core_types: environment.function_core_types,
        constructors: environment.constructors,
    };
    match core {
        Some(ty) => lower_lexical_expr_as(expr, ty, vars, types, core_types, scope),
        None => lower_lexical_expr(expr, vars, types, core_types, scope),
    }
}

/// The lexical slots visible at a suspension or at its resume point.
struct Locals {
    names: Vec<String>,
    vars: HashMap<String, usize>,
    types: HashMap<String, NativeType>,
    core_types: HashMap<String, CoreType>,
}

impl Locals {
    fn scope<'a>(&'a self, completion: Option<&'a CompletionTarget>) -> YieldLoweringScope<'a> {
        YieldLoweringScope {
            param_names: &self.names,
            params: &self.vars,
            param_types: &self.types,
            param_core_types: &self.core_types,
            completion,
        }
    }
}

/// The initializer must be emitted after its resume to preserve stable ID order.
struct PendingJoin<'a> {
    value: &'a CoreExpr,
    locals: Locals,
    prefix: Vec<NativeExpr>,
    params: Vec<NativeType>,
    target: CompletionTarget,
}

enum Pending<'a> {
    Join(PendingJoin<'a>),
    Transition {
        id: u64,
        entry: NativeExpr,
        params: Vec<NativeType>,
        captures: Vec<String>,
        span: Option<crate::terlan_syntax::span::Span>,
    },
}

/// Walk the remaining bindings backwards once. A binding shadows the outer
/// name only after its initializer, so remove the name before adding its reads.
fn live_after_joins(
    bindings: &[CoreLetBinding],
    body: &CoreExpr,
    joins: &[usize],
) -> Vec<HashSet<String>> {
    let mut live = free_variables(body);
    let mut captures = Vec::with_capacity(joins.len());
    let mut next = joins.iter().rev().peekable();
    for (index, binding) in bindings.iter().enumerate().rev() {
        if next.next_if_eq(&&index).is_some() {
            captures.push(live.clone());
            if next.peek().is_none() {
                break;
            }
        }
        match &binding.pattern {
            CorePattern::Var(name) => {
                live.remove(name);
            }
            pattern => {
                for name in super::super::expression::pattern_bound_names(pattern) {
                    live.remove(&name);
                }
            }
        }
        live.extend(free_variables(&binding.value));
    }
    captures
}

/// A flat sequence of suspending initializers must not consume a Rust frame
/// or clone the whole remaining CoreIR sequence for each continuation.
pub(super) fn lower_suspending_let_binding(
    bindings: &[CoreLetBinding],
    body: &CoreExpr,
    scope: YieldLoweringScope<'_>,
    environment: &YieldLoweringEnvironment<'_>,
    state: &mut YieldLoweringState<'_>,
) -> Result<Option<(NativeExpr, Vec<NativeContinuation>)>, super::super::NativeIrError> {
    let suspending = environment.suspending_functions;
    let mut joins = Vec::new();
    for (index, binding) in bindings.iter().enumerate() {
        if !may_suspend(&binding.value, suspending) {
            continue;
        }
        // A pattern can bind several result slots. Leave its destructuring
        // to expression lowering, which has the complete checked pattern.
        if !matches!(binding.pattern, CorePattern::Var(_))
            && composed_call_region(
                &binding.value,
                suspending,
                &|name, arity| suspending.contains(&(name.to_owned(), arity)),
                &HashMap::new(),
            )
            .is_some()
        {
            break;
        }
        joins.push(index);
    }
    if joins.is_empty() {
        return Ok(None);
    }
    let mut captures = live_after_joins(bindings, body, &joins);
    let mut pending = Vec::with_capacity(joins.len());
    let mut locals = Locals {
        names: scope.param_names.to_vec(),
        vars: scope.params.clone(),
        types: scope.param_types.clone(),
        core_types: scope.param_core_types.clone(),
    };
    let mut start = 0;
    for index in joins {
        let mut live = captures.pop().expect("one live set per join");
        let binding = &bindings[index];
        // Only a whole-call initializer can use its result directly.
        // For compound initializers, a join isolates the expression from
        // later bindings so nested calls never rebuild the lexical suffix.
        let direct = match &binding.pattern {
            CorePattern::Var(name) => super::super::call_composition::direct_call_region(
                &binding.value,
                suspending,
                &|called, arity| suspending.contains(&(called.to_owned(), arity)),
                name,
            ),
            _ => None,
        };
        if let Some(mut region) = direct {
            region.prefix = bindings[start..index].to_vec();
            let (entry, resume) = prepare_call(
                region,
                locals.scope(scope.completion),
                Some(live),
                environment,
                state,
            )?;
            let resume = resume.expect("a lexical call reserves its completion");
            pending.push(Pending::Transition {
                id: resume.id,
                entry,
                params: resume.params,
                captures: resume.captures,
                span: None,
            });
            locals = Locals {
                names: resume.names,
                vars: resume.vars,
                types: resume.types,
                core_types: resume.core_types,
            };
            start = index + 1;
            continue;
        }
        // Use the same transition ABI as a standalone yield, with the
        // suffix represented by live slots instead of a cloned expression.
        if super::super::is_process_transition(&binding.value) {
            let mut region = yield_region(&binding.value).expect("checked process transition");
            if yield_region_inputs_are_eager(&region, suspending) {
                let prefix = &bindings[start..index];
                // A shadowing prefix needs the original resume so the normal
                // yield path can freshen all subsequent references together.
                let mut names = locals
                    .names
                    .iter()
                    .map(String::as_str)
                    .collect::<HashSet<_>>();
                if prefix.iter().any(
                    |item| matches!(&item.pattern, CorePattern::Var(name) if !names.insert(name)),
                ) {
                    break;
                }
                if let Some((name, _)) = &mut region.result {
                    let CorePattern::Var(bound) = &binding.pattern else {
                        return Err("error[native_ir.let_result]: suspending let value requires a variable binding".into());
                    };
                    name.clone_from(bound);
                    region.resume = CoreExpr::Var(bound.clone());
                    live.remove(bound);
                }
                if let Some(target) = scope.completion {
                    live.extend(target.captures.iter().cloned());
                }
                region.prefix = prefix.to_vec();
                let required = live.into_iter().collect::<Vec<_>>();
                let (id, lowered) = super::yield_lowering::prepare_yield(
                    &region,
                    locals.scope(scope.completion),
                    &required,
                    environment,
                    state,
                )?;
                pending.push(Pending::Transition {
                    id,
                    entry: lowered.entry,
                    params: lowered.continuation_params,
                    captures: lowered.capture_names,
                    span: lowered.source_span,
                });
                locals = Locals {
                    names: lowered.resume_names,
                    vars: lowered.resume_vars,
                    types: lowered.resume_types,
                    core_types: lowered.resume_core_types,
                };
                start = index + 1;
                continue;
            }
        }
        if let CorePattern::Var(name) = &binding.pattern {
            live.remove(name);
        }
        if let Some(target) = scope.completion {
            live.extend(target.captures.iter().cloned());
        }
        let (join, next) = prepare_join(
            &bindings[start..index],
            &bindings[index],
            locals,
            live,
            environment,
            state,
        )?;
        pending.push(Pending::Join(join));
        locals = next;
        start = index + 1;
    }
    if pending.is_empty() {
        return Ok(None);
    }
    let resume = if start == bindings.len() {
        body.clone()
    } else {
        CoreExpr::Let {
            bindings: bindings[start..].to_vec(),
            body: Box::new(body.clone()),
        }
    };
    let (mut entry, nested) =
        lower_owned_expr_with_yields(resume, locals.scope(scope.completion), environment, state)?;
    // Direct yields precede their nested continuations. Join frames follow
    // the resume, then append any continuations created by the initializer.
    let mut continuations = std::collections::VecDeque::from(nested);
    for step in pending.into_iter().rev() {
        let join = match step {
            Pending::Join(join) => join,
            Pending::Transition {
                id,
                entry: transition,
                params,
                captures,
                span,
            } => {
                continuations.push_front(NativeContinuation {
                    id,
                    source_module: environment.module.to_string(),
                    source_function: environment.function.to_string(),
                    source_arity: environment.arity,
                    source_span: span,
                    capture_names: captures,
                    params,
                    return_type: environment.return_type,
                    body: entry,
                });
                entry = transition;
                continue;
            }
        };
        continuations.push_back(NativeContinuation {
            id: join.target.continuation_id,
            source_module: environment.module.to_string(),
            source_function: environment.function.to_string(),
            source_arity: environment.arity,
            source_span: None,
            capture_names: join.target.captures.clone(),
            params: join.params,
            return_type: environment.return_type,
            body: entry,
        });
        let (value, nested) = lower_owned_expr_with_yields(
            join.value.clone(),
            join.locals.scope(Some(&join.target)),
            environment,
            state,
        )?;
        continuations.extend(nested);
        entry = if join.prefix.is_empty() {
            value
        } else {
            NativeExpr::Let {
                bindings: join.prefix,
                body: Box::new(value),
            }
        };
    }
    Ok(Some((entry, continuations.into())))
}

/// Reserve one continuation and derive the exact lexical scope of its resume.
fn prepare_join<'a>(
    prefix: &[CoreLetBinding],
    binding: &'a CoreLetBinding,
    mut locals: Locals,
    captures: HashSet<String>,
    environment: &YieldLoweringEnvironment<'_>,
    state: &mut YieldLoweringState<'_>,
) -> super::super::NativeIrResult<(PendingJoin<'a>, Locals)> {
    let Locals {
        names: entry_names,
        vars: entry_vars,
        types: entry_types,
        core_types: entry_core_types,
    } = &mut locals;
    let mut entry_bindings = Vec::with_capacity(prefix.len());
    let mut next_entry_local = next_local_index(entry_vars);
    for binding in prefix {
        let CorePattern::Var(name) = &binding.pattern else {
            return Err(
                "error[native_ir.let_prefix]: suspending let prefix requires variable bindings"
                    .to_string()
                    .into(),
            );
        };
        let (value_type, value_core_type) =
            lexical_result_type(&binding.value, entry_types, entry_core_types, environment)
                .ok_or_else(|| {
                    format!("error[native_ir.let_prefix]: cannot infer native type for `{name}`")
                })?;
        let value = lower_prefix_value(
            &binding.value,
            value_core_type.as_ref(),
            entry_vars,
            entry_types,
            entry_core_types,
            environment,
        )?;
        entry_names.retain(|entry| entry != name);
        entry_names.push(name.clone());
        entry_vars.insert(name.clone(), next_entry_local);
        entry_types.insert(name.clone(), value_type);
        if let Some(core_type) = value_core_type {
            entry_core_types.insert(name.clone(), core_type);
        }
        entry_bindings.push(value);
        next_entry_local = next_entry_local.saturating_add(1);
    }

    let CorePattern::Var(result_name) = &binding.pattern else {
        return Err(
            "error[native_ir.let_result]: suspending let value requires a variable binding"
                .to_string()
                .into(),
        );
    };
    let (result_type, result_core_type) = lexical_result_type(
        &binding.value,
        entry_types,
        entry_core_types,
        environment,
    )
    .ok_or_else(|| {
        format!(
            "error[native_ir.let_result]: cannot infer native type for suspending binding `{result_name}`"
        )
    })?;
    let capture_names = entry_names
        .iter()
        .filter(|name| captures.contains(*name))
        .cloned()
        .collect::<Vec<_>>();
    if let Some(unknown) = captures.iter().find(|name| !entry_vars.contains_key(*name)) {
        return Err(format!(
            "error[native_ir.let_capture]: continuation references unavailable scalar `{unknown}`"
        )
        .into());
    }
    let capture_types = capture_names
        .iter()
        .map(|name| {
            entry_types.get(name).copied().ok_or_else(|| {
                format!("error[native_ir.let_capture]: scalar `{name}` has no native type")
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let continuation_id = stable_continuation_id(
        environment.module,
        environment.function,
        environment.arity,
        *state.ordinal,
    );
    *state.ordinal = state.ordinal.saturating_add(1);
    if !state.stable_ids.insert(continuation_id) {
        return Err(format!(
            "error[native_ir.continuation_id_collision]: continuation id {continuation_id} collides in module `{}`",
            environment.module
        )
        .into());
    }

    let mut resume_names = capture_names.clone();
    resume_names.push(result_name.clone());
    let mut resume_vars = capture_names
        .iter()
        .enumerate()
        .map(|(index, name)| (name.clone(), index))
        .collect::<HashMap<_, _>>();
    resume_vars.insert(result_name.clone(), capture_names.len());
    let mut resume_types = capture_names
        .iter()
        .zip(capture_types.iter().copied())
        .map(|(name, ty)| (name.clone(), ty))
        .collect::<HashMap<_, _>>();
    resume_types.insert(result_name.clone(), result_type);
    let mut resume_core_types = capture_names
        .iter()
        .filter_map(|name| {
            entry_core_types
                .get(name)
                .cloned()
                .map(|core_type| (name.clone(), core_type))
        })
        .collect::<HashMap<_, _>>();
    if let Some(result_core_type) = &result_core_type {
        resume_core_types.insert(result_name.clone(), result_core_type.clone());
    }
    let mut continuation_params = capture_types;
    continuation_params.push(result_type);
    let target = CompletionTarget {
        continuation_id,
        captures: capture_names,
        result_type,
        result_core_type,
    };
    Ok((
        PendingJoin {
            value: &binding.value,
            locals,
            prefix: entry_bindings,
            params: continuation_params,
            target,
        },
        Locals {
            names: resume_names,
            vars: resume_vars,
            types: resume_types,
            core_types: resume_core_types,
        },
    ))
}
