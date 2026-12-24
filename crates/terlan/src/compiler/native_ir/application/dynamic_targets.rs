//! Closed-world callback target flow for call-site-specialized helpers.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{CoreExpr, CoreType};

use super::{CallIdentity, Candidate};

#[cfg(test)]
#[path = "dynamic_targets_test.rs"]
mod tests;

/// Specialization can leave qualified calls in a different module from
/// the private helper they reference. Module-local inlining cannot rewrite
/// those calls, so it must preserve the referenced entry point.
#[derive(Default)]
pub(in crate::compiler::native_ir) struct QualifiedReferences {
    calls: HashMap<String, HashSet<usize>>,
    values: HashSet<String>,
}

impl QualifiedReferences {
    pub(in crate::compiler::native_ir) fn collect(
        cores: &[crate::terlan_typeck::CoreModule],
    ) -> Self {
        let mut refs = Self::default();
        for core in cores {
            for clause in core.functions.iter().flat_map(|function| &function.clauses) {
                let guard = clause
                    .guard
                    .as_ref()
                    .and_then(|guard| guard.core_expr.as_ref());
                for expr in guard.into_iter().chain(clause.body.core_expr.as_ref()) {
                    walk_expressions(expr, &mut |expr| match expr {
                        CoreExpr::Call { function, args, .. } if function.contains('.') => {
                            refs.calls
                                .entry(function.clone())
                                .or_default()
                                .insert(args.len());
                        }
                        CoreExpr::RemoteFunRef {
                            module,
                            function,
                            arity,
                        } => {
                            refs.calls
                                .entry(format!("{module}.{function}"))
                                .or_default()
                                .insert(*arity);
                        }
                        CoreExpr::Var(name) if name.contains('.') => {
                            refs.values.insert(name.clone());
                        }
                        _ => {}
                    });
                }
            }
        }
        refs
    }

    pub(in crate::compiler::native_ir) fn contains(&self, name: &str, arity: usize) -> bool {
        self.values.contains(name)
            || self
                .calls
                .get(name)
                .is_some_and(|arities| arities.contains(&arity))
    }
}

type Parameter = (usize, usize);

/// Registers concrete ABI-visible callables before lifted callbacks converge.
pub(super) fn seed_profiles(
    candidates: &[Candidate<'_>],
    selected: &[bool],
    constructor_layouts: &super::super::constructors::ApplicationLayouts,
    referenced_targets: &HashSet<u64>,
) -> Result<super::super::call_composition::DynamicCallProfiles, super::super::NativeIrError> {
    // A closure passed through a public AOT entry can name any admitted
    // callable with the same checked signature even when there is no internal
    // call site from which to infer that target. Seed those ABI-visible
    // targets as pure, then replace the seed with the converged suspension
    // profile below when the target can yield.
    let mut profiles = HashMap::new();
    for (candidate_index, candidate) in candidates.iter().enumerate() {
        if !selected[candidate_index] {
            continue;
        }
        let export_id = super::super::stable_export_id(
            &candidate.core.module,
            &candidate.function.name,
            candidate.function.arity,
        );
        // A public callable entry is not itself a function value. Closed-world
        // callback flow records every function whose identity is actually
        // captured or passed. Opaque cross-image callable boundaries are
        // excluded from in-image suspension convergence separately. Seeding
        // unreferenced public functions made unrelated same-signature helpers
        // pollute every dynamic profile.
        if !referenced_targets.contains(&export_id) {
            continue;
        }
        let constructors = &constructor_layouts[&candidate.core.module];
        let Some(parameters) = candidate
            .function
            .params
            .iter()
            .map(|parameter| {
                super::native_type_with_constructors(
                    parameter.core_ty.as_ref(),
                    &parameter.ty,
                    constructors,
                )
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let Some(result) =
            super::native_return_type_with_constructors(candidate.function, constructors)
        else {
            continue;
        };
        super::merge_dynamic_call_profile(
            &mut profiles,
            super::super::call_composition::DynamicCallSignature { parameters, result },
            export_id,
            format!(
                "{}.{}/{}",
                candidate.core.module, candidate.function.name, candidate.function.arity
            ),
            super::super::call_composition::ComposedCallProfile::pure(),
        )?;
    }
    Ok(profiles)
}

pub(super) fn restrict_profiles<'a>(
    profiles: &'a super::super::call_composition::DynamicCallProfiles,
    allowed: Option<&HashSet<u64>>,
) -> Cow<'a, super::super::call_composition::DynamicCallProfiles> {
    let Some(allowed) = allowed.filter(|allowed| !allowed.is_empty()) else {
        return Cow::Borrowed(profiles);
    };
    Cow::Owned(
        profiles
            .iter()
            .filter_map(|(signature, targets)| {
                let matching = targets
                    .iter()
                    .filter(|target| allowed.contains(&target.export_id))
                    .cloned()
                    .collect::<Vec<_>>();
                (!matching.is_empty()).then(|| (signature.clone(), matching))
            })
            .collect(),
    )
}

pub(super) fn validate_profiles(
    profiles: &super::super::call_composition::DynamicCallProfiles,
    allowed: Option<&HashSet<u64>>,
    owner: &str,
    gaps: &HashMap<u64, String>,
) -> Result<(), super::super::NativeIrError> {
    let Some(allowed) = allowed.filter(|allowed| !allowed.is_empty()) else {
        return Ok(());
    };
    let available_profiles = profiles
        .values()
        .flatten()
        .map(|target| (target.export_id, target.source.clone()))
        .collect::<Vec<_>>();
    let available = available_profiles
        .iter()
        .map(|(export_id, _)| *export_id)
        .collect::<HashSet<_>>();
    let mut missing = allowed.difference(&available).copied().collect::<Vec<_>>();
    if missing.is_empty() {
        return Ok(());
    }
    missing.sort_unstable();
    let mut available_profiles = available_profiles;
    available_profiles.sort_by_key(|(export_id, _)| *export_id);
    let missing_reasons = missing
        .iter()
        .filter_map(|export_id| {
            gaps.get(export_id)
                .map(|reason| (*export_id, reason.as_str()))
        })
        .collect::<Vec<_>>();
    Err(format!(
        "error[native_ir.dynamic_target_profile]: `{owner}` requires closure targets {missing:?} without suspension profiles; gaps {missing_reasons:?}; available targets {available_profiles:?}"
    )
    .into())
}

pub(super) struct CallbackTargets {
    pub(super) by_candidate: HashMap<usize, HashSet<u64>>,
    parameter_only: HashSet<usize>,
    pub(super) referenced: HashSet<u64>,
}

impl CallbackTargets {
    /// Keep known arguments for validation even when they are not the
    /// complete set of callables that this function can invoke.
    pub(super) fn restriction(&self, index: usize) -> Option<&HashSet<u64>> {
        self.by_candidate
            .get(&index)
            .filter(|_| self.parameter_only.contains(&index))
    }
}

/// Parameter flow is an upper bound on indirect calls only when every
/// invocation uses a tracked parameter. A callable projected from a record
/// or produced locally may have the very same signature as a parameter.
fn calls_only_tracked_parameters(
    candidate: Candidate<'_>,
    index: usize,
    targets: &HashMap<Parameter, HashSet<u64>>,
) -> bool {
    let tracked = candidate
        .function
        .params
        .iter()
        .enumerate()
        .filter(|(slot, _)| {
            targets
                .get(&(index, *slot))
                .is_some_and(|ids| !ids.is_empty())
        })
        .map(|(_, param)| param.name.as_str())
        .collect::<HashSet<_>>();
    if tracked.is_empty() {
        return false;
    }
    let shadows = |pattern: &crate::terlan_typeck::CorePattern| {
        tracked.iter().any(|name| pattern.binds_name(name))
    };
    let mut found = false;
    let mut covered = true;
    for clause in &candidate.function.clauses {
        let guard = clause
            .guard
            .as_ref()
            .and_then(|guard| guard.core_expr.as_ref());
        for expr in guard.into_iter().chain(clause.body.core_expr.as_ref()) {
            walk_while(expr, &mut |node| {
                match node {
                    CoreExpr::FunctionCall { callee, .. } => {
                        found = true;
                        covered &= matches!(callee.as_ref(), CoreExpr::Var(name) if tracked.contains(name.as_str()));
                    }
                    // Lifted bodies have their own parameter scope.
                    CoreExpr::Lam { .. } => covered = false,
                    CoreExpr::Let { bindings, .. } => {
                        covered &= !bindings.iter().any(|binding| shadows(&binding.pattern));
                    }
                    CoreExpr::Case { clauses, .. } => {
                        covered &= !clauses.iter().any(|clause| shadows(&clause.pattern));
                    }
                    CoreExpr::Try {
                        of_clauses,
                        catch_clauses,
                        ..
                    } => {
                        covered &= !of_clauses
                            .iter()
                            .chain(catch_clauses)
                            .any(|clause| shadows(&clause.pattern));
                    }
                    CoreExpr::ListComprehension { generators, .. } => {
                        covered &= !generators
                            .iter()
                            .any(|generator| shadows(&generator.pattern));
                    }
                    _ => {}
                }
                covered
            });
        }
    }
    found && covered
}

pub(super) fn callback_targets(
    candidates: &[Candidate<'_>],
    selected: &[bool],
    resolvers: &HashMap<String, HashMap<CallIdentity, usize>>,
) -> CallbackTargets {
    let closure_results = candidates
        .iter()
        .enumerate()
        .filter_map(|(index, candidate)| {
            if !selected[index] {
                return None;
            }
            let body = candidate
                .function
                .clauses
                .first()?
                .body
                .core_expr
                .as_ref()?;
            if let Some((module, function, arity)) = returned_remote_function(body) {
                return Some((
                    index,
                    super::super::stable_export_id(module, function, arity),
                ));
            }
            if let Some(function) = returned_local_function(body).filter(|function| {
                candidate
                    .function
                    .params
                    .iter()
                    .all(|parameter| parameter.name != *function)
            }) {
                let callback_arity = match candidate.function.core_return_type.as_ref()? {
                    CoreType::Arrow { params, .. } => params.len(),
                    _ => return None,
                };
                let target = resolvers[&candidate.core.module]
                    .get(&(function.to_string(), callback_arity))
                    .and_then(|target| candidates.get(*target))?;
                return Some((
                    index,
                    super::super::stable_export_id(
                        &target.core.module,
                        &target.function.name,
                        target.function.arity,
                    ),
                ));
            }
            let (lambda_params, lambda_body) = returned_lambda(body)?;
            let free = super::super::free_variables(lambda_body);
            let capture_count = candidate
                .function
                .params
                .iter()
                .filter(|parameter| free.contains(&parameter.name))
                .count();
            let name = format!(
                "$closure_{}_{}_0",
                candidate.function.name, candidate.function.arity
            );
            Some((
                index,
                super::super::stable_export_id(
                    &candidate.core.module,
                    &name,
                    capture_count.saturating_add(lambda_params),
                ),
            ))
        })
        .collect::<HashMap<_, _>>();
    let mut targets = HashMap::<Parameter, HashSet<u64>>::new();
    let mut forwards = Vec::<(Parameter, Parameter)>::new();
    for (caller_index, caller) in candidates.iter().enumerate() {
        if !selected[caller_index] {
            continue;
        }
        let Some(body) = caller
            .function
            .clauses
            .first()
            .and_then(|clause| clause.body.core_expr.as_ref())
        else {
            continue;
        };
        walk_calls(body, &mut |function, args| {
            let resolver = &resolvers[&caller.core.module];
            let Some(callee_index) = resolver.get(&(function.to_string(), args.len())).copied()
            else {
                return;
            };
            let callee = &candidates[callee_index];
            for (parameter_index, (parameter, argument)) in
                callee.function.params.iter().zip(args).enumerate()
            {
                let Some(CoreType::Arrow {
                    params: callback_params,
                    ..
                }) = parameter.core_ty.as_ref()
                else {
                    continue;
                };
                let destination = (callee_index, parameter_index);
                collect_argument_targets(
                    argument,
                    TargetCollection {
                        callback_arity: callback_params.len(),
                        caller_index,
                        caller,
                        resolver,
                        candidates,
                        closure_results: &closure_results,
                        destination,
                    },
                    targets.entry(destination).or_default(),
                    &mut forwards,
                );
            }
        });
    }
    loop {
        let mut changed = false;
        for (source, destination) in &forwards {
            let incoming = targets.get(source).cloned().unwrap_or_default();
            let destination = targets.entry(*destination).or_default();
            let before = destination.len();
            destination.extend(incoming);
            changed |= destination.len() != before;
        }
        if !changed {
            break;
        }
    }
    let mut by_candidate = HashMap::<usize, HashSet<u64>>::new();
    for (&(candidate, _), values) in &targets {
        by_candidate.entry(candidate).or_default().extend(values);
    }
    let parameter_only = by_candidate
        .keys()
        .copied()
        .filter(|&index| calls_only_tracked_parameters(candidates[index], index, &targets))
        .collect();
    // Factories can put a named function in a record without ever
    // passing it through an arrow parameter. Its suspension profile still
    // contributes to indirect dispatch, independently of parameter flow.
    let referenced = by_candidate
        .values()
        .flatten()
        .chain(closure_results.values())
        .copied()
        .collect();
    CallbackTargets {
        by_candidate,
        parameter_only,
        referenced,
    }
}

fn returned_local_function(expr: &CoreExpr) -> Option<&str> {
    match expr {
        CoreExpr::Var(function) => Some(function),
        CoreExpr::Let { body, .. } | CoreExpr::Cast { expr: body, .. } => {
            returned_local_function(body)
        }
        CoreExpr::If { clauses } => clauses
            .iter()
            .find_map(|clause| returned_local_function(&clause.body)),
        _ => None,
    }
}

fn returned_remote_function(expr: &CoreExpr) -> Option<(&str, &str, usize)> {
    match expr {
        CoreExpr::RemoteFunRef {
            module,
            function,
            arity,
        } => Some((module, function, *arity)),
        CoreExpr::Let { body, .. } | CoreExpr::Cast { expr: body, .. } => {
            returned_remote_function(body)
        }
        CoreExpr::If { clauses } => clauses
            .iter()
            .find_map(|clause| returned_remote_function(&clause.body)),
        _ => None,
    }
}

pub(super) fn returned_lambda(expr: &CoreExpr) -> Option<(usize, &CoreExpr)> {
    match expr {
        CoreExpr::Lam { params, body, .. } => Some((params.len(), body)),
        CoreExpr::Let { body, .. } | CoreExpr::Cast { expr: body, .. } => returned_lambda(body),
        CoreExpr::If { clauses } => clauses
            .iter()
            .find_map(|clause| returned_lambda(&clause.body)),
        _ => None,
    }
}

struct TargetCollection<'a> {
    callback_arity: usize,
    caller_index: usize,
    caller: &'a Candidate<'a>,
    resolver: &'a HashMap<CallIdentity, usize>,
    candidates: &'a [Candidate<'a>],
    closure_results: &'a HashMap<usize, u64>,
    destination: Parameter,
}

fn collect_argument_targets(
    argument: &CoreExpr,
    context: TargetCollection<'_>,
    concrete: &mut HashSet<u64>,
    forwards: &mut Vec<(Parameter, Parameter)>,
) {
    let TargetCollection {
        callback_arity,
        caller_index,
        caller,
        resolver,
        candidates,
        closure_results,
        destination,
    } = context;
    match argument {
        CoreExpr::Call { function, args, .. } => {
            if let Some(owner) = resolver.get(&(function.clone(), args.len())) {
                if let Some(target) = closure_results.get(owner) {
                    concrete.insert(*target);
                }
            }
        }
        CoreExpr::RemoteFunRef {
            module,
            function,
            arity,
        } if *arity == callback_arity => {
            concrete.insert(super::super::stable_export_id(module, function, *arity));
        }
        CoreExpr::Var(name) => {
            if let Some(parameter_index) = caller
                .function
                .params
                .iter()
                .position(|parameter| parameter.name == *name)
            {
                forwards.push(((caller_index, parameter_index), destination));
            } else if let Some(target) = resolver
                .get(&(name.clone(), callback_arity))
                .and_then(|candidate| candidates.get(*candidate))
            {
                concrete.insert(super::super::stable_export_id(
                    &target.core.module,
                    &target.function.name,
                    target.function.arity,
                ));
            }
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                collect_argument_targets(
                    &clause.body,
                    TargetCollection {
                        callback_arity,
                        caller_index,
                        caller,
                        resolver,
                        candidates,
                        closure_results,
                        destination,
                    },
                    concrete,
                    forwards,
                );
            }
        }
        CoreExpr::Cast { expr, .. } => collect_argument_targets(
            expr,
            TargetCollection {
                callback_arity,
                caller_index,
                caller,
                resolver,
                candidates,
                closure_results,
                destination,
            },
            concrete,
            forwards,
        ),
        _ => {}
    }
}

/// Visits ordinary calls using the same exhaustive traversal as admission.
pub(in crate::compiler::native_ir) fn walk_calls(
    expr: &CoreExpr,
    visit: &mut impl FnMut(&str, &[CoreExpr]),
) {
    walk_expressions(expr, &mut |expression| {
        if let CoreExpr::Call { function, args, .. } = expression {
            visit(function, args);
        }
    });
}

/// Recursion during evaluation stops at lambda creation. Calls in its body
/// are dependencies of the lifted callable and remain visible to walk_calls.
pub(in crate::compiler::native_ir) fn walk_immediate_calls(
    expr: &CoreExpr,
    visit: &mut impl FnMut(&str, &[CoreExpr]),
) {
    walk_while(expr, &mut |expression| {
        if let CoreExpr::Call { function, args, .. } = expression {
            visit(function, args);
        }
        !matches!(expression, CoreExpr::Lam { .. })
    });
}

/// Visits every expression, including guards, casts, and callable references.
pub(in crate::compiler::native_ir) fn walk_expressions(
    expr: &CoreExpr,
    visit: &mut impl FnMut(&CoreExpr),
) {
    walk_while(expr, &mut |expression| {
        visit(expression);
        true
    });
}

/// Descend only when the visitor has not already handled a lexical scope.
pub(in crate::compiler::native_ir) fn walk_while<'a>(
    expr: &'a CoreExpr,
    visit: &mut impl FnMut(&'a CoreExpr) -> bool,
) {
    if !visit(expr) {
        return;
    }
    match expr {
        CoreExpr::Call { args, .. }
        | CoreExpr::RemoteCall { args, .. }
        | CoreExpr::ConstructorCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => {
            args.iter().for_each(|argument| walk_while(argument, visit));
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. }
        | CoreExpr::FunctionCall {
            callee: receiver,
            args,
        } => {
            walk_while(receiver, visit);
            args.iter().for_each(|argument| walk_while(argument, visit));
        }
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            items.iter().for_each(|item| walk_while(item, visit));
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        }
        | CoreExpr::BinaryOp {
            left: head,
            right: tail,
            ..
        } => {
            walk_while(head, visit);
            walk_while(tail, visit);
        }
        CoreExpr::Map(fields) => fields
            .iter()
            .for_each(|field| walk_while(&field.value, visit)),
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            fields
                .iter()
                .for_each(|field| walk_while(&field.value, visit))
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            walk_while(base, visit);
            fields
                .iter()
                .for_each(|field| walk_while(&field.value, visit));
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::Cast { expr: base, .. }
        | CoreExpr::UnaryOp { operand: base, .. } => walk_while(base, visit),
        CoreExpr::Let { bindings, body } => {
            bindings
                .iter()
                .for_each(|binding| walk_while(&binding.value, visit));
            walk_while(body, visit);
        }
        CoreExpr::If { clauses } => clauses.iter().for_each(|clause| {
            walk_while(&clause.condition, visit);
            walk_while(&clause.body, visit);
        }),
        CoreExpr::Case { scrutinee, clauses } => {
            walk_while(scrutinee, visit);
            clauses.iter().for_each(|clause| {
                if let Some(guard) = &clause.guard {
                    walk_while(guard, visit);
                }
                walk_while(&clause.body, visit);
            });
        }
        CoreExpr::Lam { body, .. } => walk_while(body, visit),
        CoreExpr::ConstructorChain { args, record, .. } => {
            args.iter().for_each(|argument| walk_while(argument, visit));
            walk_while(record, visit);
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            walk_while(expr, visit);
            generators
                .iter()
                .for_each(|generator| walk_while(&generator.source, visit));
            guards.iter().for_each(|guard| walk_while(guard, visit));
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            walk_while(body, visit);
            of_clauses.iter().chain(catch_clauses).for_each(|clause| {
                if let Some(guard) = &clause.guard {
                    walk_while(guard, visit);
                }
                walk_while(&clause.body, visit);
            });
            if let Some(after) = after_clause {
                walk_while(&after.trigger, visit);
                walk_while(&after.body, visit);
            }
        }
        CoreExpr::SqlQuery { parameters, .. } => parameters
            .iter()
            .for_each(|parameter| walk_while(parameter, visit)),
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
}
