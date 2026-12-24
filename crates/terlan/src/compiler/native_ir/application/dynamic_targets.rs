//! Closed-world callback target flow for call-site-specialized helpers.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{CoreExpr, CoreType};

use super::super::call_composition::{
    ComposedCallProfile, DynamicCallProfiles, DynamicCallSignature, DynamicTargetProfile,
};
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
) -> ProfileTable {
    // A closure passed through a public AOT entry can name any admitted
    // callable with the same checked signature even when there is no internal
    // call site from which to infer that target. Seed those ABI-visible
    // targets as pure, then replace the seed with the converged suspension
    // profile below when the target can yield.
    let mut profiles = ProfileTable::default();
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
        profiles.merge(
            &DynamicCallSignature { parameters, result },
            export_id,
            || {
                format!(
                    "{}.{}/{}",
                    candidate.core.module, candidate.function.name, candidate.function.arity
                )
            },
            ComposedCallProfile::pure(),
        );
    }
    profiles
}

/// Maintain both directions as profiles converge. An export may have
/// several signatures. Its position within a signature can change whenever
/// another target is inserted, so the index stores signatures, never offsets.
#[derive(Default)]
pub(super) struct ProfileTable {
    profiles: DynamicCallProfiles,
    by_export: HashMap<u64, smallvec::SmallVec<[DynamicCallSignature; 1]>>,
}

impl ProfileTable {
    pub(super) fn all(&self) -> &DynamicCallProfiles {
        &self.profiles
    }

    pub(super) fn merge(
        &mut self,
        signature: &DynamicCallSignature,
        export_id: u64,
        source: impl FnOnce() -> String,
        incoming: ComposedCallProfile,
    ) -> bool {
        let targets = self.profiles.entry(signature.clone()).or_default();
        match targets.binary_search_by_key(&export_id, |target| target.export_id) {
            Ok(at) => {
                let current = &mut targets[at].profile;
                if *current == incoming {
                    return false;
                }
                *current = incoming;
            }
            Err(at) => {
                targets.insert(
                    at,
                    DynamicTargetProfile {
                        export_id,
                        source: source(),
                        profile: incoming,
                    },
                );
                self.by_export
                    .entry(export_id)
                    .or_default()
                    .push(signature.clone());
            }
        }
        true
    }

    /// The full table stays borrowed for unknown targets. For known ones
    /// visit only the requested exports and retain the table's stable order.
    pub(super) fn restrict(&self, allowed: Option<&HashSet<u64>>) -> Cow<'_, DynamicCallProfiles> {
        let Some(allowed) = allowed.filter(|allowed| !allowed.is_empty()) else {
            return Cow::Borrowed(&self.profiles);
        };
        let mut restricted = DynamicCallProfiles::new();
        let mut ids = allowed.iter().copied().collect::<Vec<_>>();
        ids.sort_unstable();
        for id in ids {
            let Some(signatures) = self.by_export.get(&id) else {
                continue;
            };
            for signature in signatures {
                let targets = &self.profiles[signature];
                let at = targets
                    .binary_search_by_key(&id, |target| target.export_id)
                    .expect("profile index points to an inserted export");
                restricted
                    .entry(signature.clone())
                    .or_default()
                    .push(targets[at].clone());
            }
        }
        Cow::Owned(restricted)
    }

    pub(super) fn validate(
        &self,
        allowed: Option<&HashSet<u64>>,
        owner: &str,
        gaps: &HashMap<u64, String>,
    ) -> Result<(), super::super::NativeIrError> {
        let Some(allowed) = allowed.filter(|allowed| !allowed.is_empty()) else {
            return Ok(());
        };
        let mut missing = allowed
            .iter()
            .filter(|id| !self.by_export.contains_key(*id))
            .copied()
            .collect::<Vec<_>>();
        if missing.is_empty() {
            return Ok(());
        }
        missing.sort_unstable();
        let mut available_profiles = self
            .profiles
            .values()
            .flatten()
            .map(|target| (target.export_id, target.source.as_str()))
            .collect::<Vec<_>>();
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
}

pub(super) struct CallbackTargets {
    pub(super) closure_factories: HashSet<usize>,
    pub(super) by_candidate: HashMap<usize, HashSet<u64>>,
    invocations: HashMap<usize, Invocations>,
    factory_exports: HashMap<usize, u64>,
    pub(super) referenced: HashSet<u64>,
}

impl CallbackTargets {
    /// Bind lexical factory calls to the actual lifted export. Refuse to
    /// predict the ordinal or capture count of a conditional factory.
    pub(super) fn observe_factory(
        &mut self,
        index: usize,
        body: &super::super::NativeExpr,
        lifted: &[super::super::NativeFunction],
        gaps: &HashMap<u64, String>,
    ) {
        use crate::runtime::native_image::managed::encode_closure_allocation;
        self.factory_exports.remove(&index);
        if let (super::super::NativeExpr::MakeClosure { encoded, .. }, [target]) = (body, lifted) {
            if !gaps.contains_key(&target.export_id)
                && encode_closure_allocation(target.export_id)
                    .is_ok_and(|bytes| bytes.as_slice() == encoded.as_ref())
            {
                self.factory_exports.insert(index, target.export_id);
            }
        }
    }

    /// Unknown origins require the full table. Keep parameter evidence
    /// separately for validation even when narrowing is impossible.
    pub(super) fn restriction(&self, index: usize) -> Option<Cow<'_, HashSet<u64>>> {
        let proof = self.invocations.get(&index)?;
        if proof.factories.is_empty() {
            return Some(Cow::Borrowed(&proof.exports));
        }
        let mut exports = proof.exports.clone();
        for owner in &proof.factories {
            exports.insert(*self.factory_exports.get(owner)?);
        }
        Some(Cow::Owned(exports))
    }
}

#[derive(Default)]
struct Invocations {
    exports: HashSet<u64>,
    factories: HashSet<usize>,
}

struct InvocationScope<'a> {
    resolver: &'a HashMap<CallIdentity, usize>,
    parameters: HashMap<&'a str, &'a HashSet<u64>>,
    bindings: Vec<&'a crate::terlan_typeck::CoreLetBinding>,
    invoked: Invocations,
}

impl<'a> InvocationScope<'a> {
    /// Follow copies in their original lexical scope. Every arm of a
    /// conditional must be known before any of its targets can be used.
    fn resolve(&mut self, mut expr: &'a CoreExpr, mut end: usize) -> bool {
        loop {
            match expr {
                CoreExpr::Call { function, args, .. } => {
                    let Some(&owner) = self.resolver.get(&(function.clone(), args.len())) else {
                        return false;
                    };
                    self.invoked.factories.insert(owner);
                    return true;
                }
                CoreExpr::Var(name) => {
                    if let Some(position) = self.bindings[..end]
                        .iter()
                        .rposition(|b| b.pattern.binds_name(name))
                    {
                        let binding = self.bindings[position];
                        if !matches!(&binding.pattern, crate::terlan_typeck::CorePattern::Var(_)) {
                            return false;
                        }
                        end = position;
                        expr = &binding.value;
                    } else if let Some(exports) = self.parameters.get(name.as_str()) {
                        self.invoked.exports.extend(exports.iter().copied());
                        return true;
                    } else {
                        return false;
                    }
                }
                CoreExpr::Cast { expr: inner, .. } => expr = inner,
                CoreExpr::If { clauses } => {
                    return !clauses.is_empty()
                        && clauses.iter().all(|clause| self.resolve(&clause.body, end))
                }
                _ => return false,
            }
        }
    }

    fn covers(&mut self, node: &'a CoreExpr) -> bool {
        use crate::terlan_typeck::CorePattern;
        let shadows = |pattern: &CorePattern| {
            self.parameters.keys().any(|name| pattern.binds_name(name)) ||
            self.bindings.iter().any(|binding| matches!(&binding.pattern, CorePattern::Var(name) if pattern.binds_name(name)))
        };
        match node {
            CoreExpr::Let { bindings, body } => {
                let mark = self.bindings.len();
                for binding in bindings {
                    if !self.covers(&binding.value) {
                        return false;
                    }
                    self.bindings.push(binding);
                }
                let covered = self.covers(body);
                self.bindings.truncate(mark);
                return covered;
            }
            CoreExpr::FunctionCall { callee, .. } => {
                if !self.resolve(callee, self.bindings.len()) {
                    return false;
                }
            }
            CoreExpr::Lam { .. } => return false,
            CoreExpr::Case { clauses, .. } if clauses.iter().any(|c| shadows(&c.pattern)) => {
                return false
            }
            CoreExpr::Try {
                of_clauses,
                catch_clauses,
                ..
            } if of_clauses
                .iter()
                .chain(catch_clauses)
                .any(|c| shadows(&c.pattern)) =>
            {
                return false
            }
            CoreExpr::ListComprehension { generators, .. }
                if generators.iter().any(|g| shadows(&g.pattern)) =>
            {
                return false
            }
            _ => {}
        }
        !super::super::application_calls::any_child(node, |child| !self.covers(child))
    }
}

fn invocation_targets(
    candidate: Candidate<'_>,
    index: usize,
    targets: &HashMap<Parameter, HashSet<u64>>,
    resolver: &HashMap<CallIdentity, usize>,
) -> Option<Invocations> {
    let parameters = candidate
        .function
        .params
        .iter()
        .enumerate()
        .filter_map(|(slot, param)| {
            let ids = targets.get(&(index, slot)).filter(|ids| !ids.is_empty())?;
            Some((param.name.as_str(), ids))
        })
        .collect();
    let mut scope = InvocationScope {
        resolver,
        parameters,
        bindings: Vec::new(),
        invoked: Invocations::default(),
    };
    for clause in &candidate.function.clauses {
        let guard = clause.guard.as_ref().and_then(|g| g.core_expr.as_ref());
        for expr in guard.into_iter().chain(clause.body.core_expr.as_ref()) {
            if !scope.covers(expr) {
                return None;
            }
        }
    }
    let proof = scope.invoked;
    (!proof.exports.is_empty() || !proof.factories.is_empty()).then_some(proof)
}

/// Collect callback evidence as admission resolves each call, including
/// those inside deferred scopes. Forwarding is settled after all callers.
pub(super) struct CallbackFlow {
    closure_factories: HashSet<usize>,
    closure_results: HashMap<usize, u64>,
    targets: HashMap<Parameter, HashSet<u64>>,
    incomplete: HashSet<Parameter>,
    forwards: Vec<(Parameter, Parameter)>,
}

impl CallbackFlow {
    pub(super) fn new(
        candidates: &[Candidate<'_>],
        selected: &[bool],
        resolvers: &HashMap<String, HashMap<CallIdentity, usize>>,
    ) -> Self {
        let mut closure_factories = HashSet::new();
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
                let returned = ReturnedCallables::collect(body);
                if returned.lambda.is_some() {
                    closure_factories.insert(index);
                }
                if let Some((module, function, arity)) = returned.remote {
                    return Some((
                        index,
                        super::super::stable_export_id(module, function, arity),
                    ));
                }
                if let Some(function) = returned.local.filter(|function| {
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
                let (lambda_params, lambda_body) = returned.lambda?;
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
        Self {
            closure_factories,
            closure_results,
            targets: HashMap::new(),
            incomplete: HashSet::new(),
            forwards: Vec::new(),
        }
    }

    pub(super) fn record(
        &mut self,
        candidates: &[Candidate<'_>],
        resolver: &HashMap<CallIdentity, usize>,
        caller_index: usize,
        callee_index: usize,
        args: &[CoreExpr],
    ) {
        let caller = &candidates[caller_index];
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
            let complete = collect_argument_targets(
                argument,
                TargetCollection {
                    callback_arity: callback_params.len(),
                    caller_index,
                    caller,
                    resolver,
                    candidates,
                    closure_results: &self.closure_results,
                    destination,
                },
                self.targets.entry(destination).or_default(),
                &mut self.forwards,
            );
            if !complete {
                self.incomplete.insert(destination);
            }
        }
    }

    pub(super) fn finish(
        self,
        candidates: &[Candidate<'_>],
        resolvers: &HashMap<String, HashMap<CallIdentity, usize>>,
        scopes: &[super::ReuseScope],
    ) -> CallbackTargets {
        let Self {
            closure_factories,
            closure_results,
            mut targets,
            mut incomplete,
            forwards,
        } = self;
        propagate_targets(&mut targets, forwards, &mut incomplete);
        let mut by_candidate = HashMap::<usize, HashSet<u64>>::new();
        for (&(candidate, _), values) in &targets {
            by_candidate.entry(candidate).or_default().extend(values);
        }
        // A partial target set still participates in validation. It cannot
        // prove a restriction, even when another caller supplies a known ID.
        targets.retain(|slot, _| !incomplete.contains(slot));
        let invocations = scopes
            .iter()
            .enumerate()
            .filter_map(|(index, scope)| {
                if *scope != super::ReuseScope::Dynamic {
                    return None;
                }
                let candidate = candidates[index];
                let proof = invocation_targets(
                    candidate,
                    index,
                    &targets,
                    &resolvers[&candidate.core.module],
                )?;
                Some((index, proof))
            })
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
            closure_factories,
            by_candidate,
            invocations,
            factory_exports: HashMap::new(),
            referenced,
        }
    }
}

/// Each new (parameter, export) pair propagates once. Cycles terminate
/// without rescanning unrelated edges or cloning whole target sets.
fn propagate_targets(
    targets: &mut HashMap<Parameter, HashSet<u64>>,
    forwards: Vec<(Parameter, Parameter)>,
    incomplete: &mut HashSet<Parameter>,
) {
    if forwards.is_empty() {
        return;
    }
    let mut edges = HashMap::<Parameter, Vec<Parameter>>::new();
    for (source, destination) in forwards {
        edges.entry(source).or_default().push(destination);
    }
    let mut work = Vec::new();
    for &source in edges.keys() {
        if let Some(ids) = targets.get(&source) {
            work.extend(ids.iter().map(|&id| (source, id)));
        }
    }
    while let Some((source, id)) = work.pop() {
        if let Some(destinations) = edges.get(&source) {
            for &destination in destinations {
                if targets.entry(destination).or_default().insert(id) {
                    work.push((destination, id));
                }
            }
        }
    }
    // Propagate unknown inputs after settling cycles. A cycle with a
    // concrete seed is resolved, whereas an unseeded source stays open.
    incomplete.extend(
        edges
            .keys()
            .filter(|slot| targets.get(slot).is_none_or(HashSet::is_empty))
            .copied(),
    );
    let mut open = incomplete.iter().copied().collect::<Vec<_>>();
    while let Some(source) = open.pop() {
        if let Some(destinations) = edges.get(&source) {
            for &destination in destinations {
                if incomplete.insert(destination) {
                    open.push(destination);
                }
            }
        }
    }
}

/// Each category keeps the first match in source order. A named return
/// takes precedence for export lookup, while a lambda in another branch
/// still requires the factory to participate in profile convergence.
#[derive(Default)]
struct ReturnedCallables<'a> {
    remote: Option<(&'a str, &'a str, usize)>,
    local: Option<&'a str>,
    lambda: Option<(usize, &'a CoreExpr)>,
}

impl<'a> ReturnedCallables<'a> {
    fn collect(body: &'a CoreExpr) -> Self {
        let mut found = Self::default();
        let mut pending = Vec::new();
        let mut expr = body;
        loop {
            match expr {
                CoreExpr::RemoteFunRef {
                    module,
                    function,
                    arity,
                } => {
                    found.remote.get_or_insert((module, function, *arity));
                }
                CoreExpr::Var(function) => {
                    found.local.get_or_insert(function);
                }
                CoreExpr::Lam { params, body, .. } => {
                    found.lambda.get_or_insert((params.len(), body));
                }
                CoreExpr::Let { body, .. } | CoreExpr::Cast { expr: body, .. } => {
                    expr = body;
                    continue;
                }
                CoreExpr::If { clauses } => {
                    pending.extend(clauses.iter().rev().map(|clause| &clause.body))
                }
                _ => {}
            }
            let Some(next) = pending.pop() else {
                break;
            };
            expr = next;
        }
        found
    }
}

#[derive(Clone, Copy)]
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
) -> bool {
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
            let Some(owner) = resolver.get(&(function.clone(), args.len())) else {
                return false;
            };
            let Some(target) = closure_results.get(owner) else {
                return false;
            };
            concrete.insert(*target);
            // ReturnedCallables keeps a representative for reachability.
            // A single result cannot stand in for all conditional returns.
            matches!(
                candidates[*owner]
                    .function
                    .clauses
                    .first()
                    .and_then(|c| c.body.core_expr.as_ref()),
                Some(CoreExpr::Var(_) | CoreExpr::RemoteFunRef { .. } | CoreExpr::Lam { .. })
            )
        }
        CoreExpr::RemoteFunRef {
            module,
            function,
            arity,
        } if *arity == callback_arity => {
            concrete.insert(super::super::stable_export_id(module, function, *arity));
            true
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
            } else {
                return false;
            }
            true
        }
        CoreExpr::If { clauses } => {
            let mut complete = !clauses.is_empty();
            for clause in clauses {
                complete &= collect_argument_targets(&clause.body, context, concrete, forwards);
            }
            complete
        }
        CoreExpr::Cast { expr, .. } => collect_argument_targets(expr, context, concrete, forwards),
        _ => false,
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

#[cfg(test)]
pub(in crate::compiler::native_ir) use super::super::application_calls::walk_immediate_calls;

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
    super::super::application_calls::any_child(expr, |child| {
        walk_while(child, visit);
        false
    });
}
