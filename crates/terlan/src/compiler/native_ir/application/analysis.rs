//! Application-wide suspension and composition analysis.

use super::*;

/// Reuse must account for the entire lowered body, including deferred
/// scopes. A missing body or any unresolved call rules out a cache hit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ReuseScope {
    Blocked,
    Direct,
    DefinesCallable,
    Dynamic,
}

impl ReuseScope {
    fn observe(&mut self, expr: &CoreExpr) {
        match expr {
            CoreExpr::RemoteCall { .. } | CoreExpr::MutableReceiverCall { .. } => {
                *self = Self::Blocked
            }
            // Only invocation consumes the dynamic target table. The full
            // walk also sees invocations inside lifted lambda bodies.
            CoreExpr::FunctionCall { .. } if *self != Self::Blocked => *self = Self::Dynamic,
            CoreExpr::Lam { .. } | CoreExpr::RemoteFunRef { .. } if *self == Self::Direct => {
                *self = Self::DefinesCallable
            }
            _ => {}
        }
    }
}

/// Resolved once per selected body. Multiple calls to one target need
/// separate continuations, even though they share a dependency.
pub(super) struct ImmediateCalls {
    targets: Vec<Vec<usize>>,
    transitions: Vec<usize>,
    reuse: Vec<ReuseScope>,
}

impl ImmediateCalls {
    fn new(size: usize) -> Self {
        Self {
            targets: vec![Vec::new(); size],
            transitions: vec![0; size],
            reuse: vec![ReuseScope::Blocked; size],
        }
    }

    pub(super) fn reuse_scopes(&self) -> &[ReuseScope] {
        &self.reuse
    }

    pub(super) fn into_reuse_scopes(self) -> Vec<ReuseScope> {
        self.reuse
    }

    /// Resolve each source call once. Retain site multiplicity in the
    /// current scope and include deferred references only in profile order.
    fn record(
        &mut self,
        index: usize,
        body: &CoreExpr,
        resolver: &HashMap<CallIdentity, usize>,
        mut resolved: impl FnMut(usize, &[CoreExpr]),
    ) -> Vec<usize> {
        let calls = &mut self.targets[index];
        let mut deferred = Vec::new();
        let mut scope = ReuseScope::Direct;
        let mut observe = |expr: &CoreExpr, targets: &mut Vec<usize>| {
            scope.observe(expr);
            if let CoreExpr::Call { function, args, .. } = expr {
                if let Some(&target) = resolver.get(&(function.clone(), args.len())) {
                    targets.push(target);
                    resolved(target, args);
                }
            }
        };
        self.transitions[index] =
            super::super::application_calls::walk_call_scope(body, &mut |node| {
                observe(node, calls);
                if let CoreExpr::Lam { body, .. } = node {
                    super::dynamic_targets::walk_expressions(body, &mut |expr| {
                        observe(expr, &mut deferred)
                    });
                }
            });
        self.reuse[index] = scope;
        calls.sort_unstable();
        let mut all = calls.clone();
        if !deferred.is_empty() {
            all.append(&mut deferred);
            all.sort_unstable();
        }
        all.dedup();
        all
    }

    /// Callback discovery can expand the suspension set. Recompute the
    /// membership decisions, without resolving names or walking CoreIR.
    fn dependencies(&self, index: usize, suspending: &HashSet<usize>) -> Option<Vec<usize>> {
        let mut targets = Vec::new();
        let mut count = self.transitions[index];
        for &target in &self.targets[index] {
            if suspending.contains(&target) {
                count += 1;
                if targets.last() != Some(&target) {
                    targets.push(target);
                }
            }
        }
        (1..=super::super::call_composition::MAX_COMPOSED_CALL_CONTINUATIONS)
            .contains(&count)
            .then_some(targets)
    }

    pub(super) fn composable_candidates(
        &self,
        recursion: &CandidateRecursion,
        suspending: &HashSet<usize>,
        order: &[usize],
    ) -> HashSet<usize> {
        let mut dependencies = vec![None; self.targets.len()];
        for &index in order {
            dependencies[index] = self.dependencies(index, suspending);
        }
        // Both ordinary calls and proven recursive components can establish
        // membership. Wake only the proofs that consume a newly admitted ID.
        let mut pending = Vec::new();
        let mut waiting = vec![Vec::new(); self.targets.len()];
        let mut proofs = Vec::new();
        for index in order {
            let Some(targets) = &dependencies[*index] else {
                continue;
            };
            if targets.is_empty() {
                pending.push(*index);
            } else {
                for &target in targets {
                    waiting[target].push(proofs.len());
                }
                proofs.push((std::slice::from_ref(index), targets.len()));
            }
        }
        for (index, component) in recursion.components.iter().enumerate() {
            let Some(members) = component else { continue };
            if members.first() != Some(&index) || members.iter().any(|&i| dependencies[i].is_none())
            {
                continue;
            }
            // Only termination evidence permits assuming internal edges.
            // Multiple members can depend on the same external function.
            let mut missing = 0;
            for &member in members {
                for &target in dependencies[member].as_ref().expect("checked component") {
                    if members.binary_search(&target).is_err() {
                        waiting[target].push(proofs.len());
                        missing += 1;
                    }
                }
            }
            if missing == 0 {
                pending.extend_from_slice(members);
            } else {
                proofs.push((members.as_slice(), missing));
            }
        }

        let mut admitted = HashSet::new();
        while let Some(index) = pending.pop() {
            if admitted.insert(index) {
                for &proof in &waiting[index] {
                    let (members, missing) = &mut proofs[proof];
                    *missing -= 1;
                    if *missing == 0 {
                        pending.extend_from_slice(members);
                    }
                }
            }
        }
        admitted
    }
}

/// Immutable for one admitted inventory, including when callback visibility
/// changes the active suspension set. Never reused across CoreIR revisions.
pub(super) struct CandidateRecursion {
    pub(super) components: Vec<Option<Vec<usize>>>,
    pub(super) tail_calls: Vec<bool>,
}

impl CandidateRecursion {
    pub(super) fn collect(candidates: &[Candidate<'_>], selected: &[bool]) -> Self {
        let mut components = Vec::with_capacity(candidates.len());
        let mut tail_calls = Vec::with_capacity(candidates.len());
        // Admission groups candidates by unique module and rejects duplicate
        // local identities. Termination evidence may still describe overloads.
        for group in candidates.chunk_by(|left, right| left.core.module == right.core.module) {
            let mut proofs = HashMap::new();
            for proof in &group[0].core.termination.functions {
                proofs
                    .entry((proof.function.as_str(), proof.arity))
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(proof));
            }
            let start = components.len();
            let names = std::cell::LazyCell::new(|| {
                group
                    .iter()
                    .enumerate()
                    .filter(|(offset, _)| selected[start + offset])
                    .map(|(offset, member)| {
                        (
                            format!("{}/{}", member.function.name, member.function.arity),
                            start + offset,
                        )
                    })
                    .collect::<HashMap<_, _>>()
            });
            for candidate in group {
                let index = components.len();
                let proof = proofs
                    .get(&(candidate.function.name.as_str(), candidate.function.arity))
                    .copied()
                    .flatten();
                tail_calls.push(proof.is_some_and(|proof| {
                    proof.recursive_calls.iter().any(|edge| edge.tail_position)
                }));
                let members = if selected[index] && specialized_self_call(candidate) {
                    Some(vec![index])
                } else {
                    proof
                        .filter(|proof| {
                            !proof.component.is_empty() && !proof.recursive_calls.is_empty()
                        })
                        .and_then(|proof| {
                            let mut members = proof
                                .component
                                .iter()
                                .map(|name| names.get(name).copied())
                                .collect::<Option<Vec<_>>>()?;
                            members.sort_unstable();
                            members.dedup();
                            Some(members)
                        })
                };
                components.push(members);
            }
        }
        Self {
            components,
            tail_calls,
        }
    }
}

fn specialized_self_call(candidate: &Candidate<'_>) -> bool {
    let Some(specialized) = candidate.function.name.strip_prefix("$aot_generic_") else {
        return false;
    };
    let Some(body) = candidate
        .function
        .clauses
        .first()
        .and_then(|clause| clause.body.core_expr.as_ref())
    else {
        return false;
    };
    let mut self_recursive = false;
    let source_name = specialized.rsplit_once('_').map(|(source, _)| source);
    super::dynamic_targets::walk_calls(body, &mut |function, args| {
        if (function == candidate.function.name || source_name == Some(function))
            && args.len() == candidate.function.arity
        {
            self_recursive = true;
        }
    });
    self_recursive
}

/// Resolver projections shared by every candidate declared in one module.
pub(super) struct CandidateAdmissionEnvironment<'a> {
    pub(super) identities: HashSet<(&'a str, usize)>,
    pub(super) suspending: HashSet<CallIdentity>,
    pub(super) composable: HashSet<CallIdentity>,
}

/// Projects immutable candidate-admission inputs once per application module.
pub(super) fn candidate_admission_environments<'a>(
    resolvers: &'a HashMap<String, HashMap<CallIdentity, usize>>,
    suspending: &HashSet<usize>,
    composable: &HashSet<usize>,
) -> HashMap<&'a str, CandidateAdmissionEnvironment<'a>> {
    resolvers
        .iter()
        .map(|(module, resolver)| {
            let identities = resolver
                .keys()
                .map(|(name, arity)| (name.as_str(), *arity))
                .collect();
            let suspending = resolved_names(resolver, suspending);
            let composable = resolved_names(resolver, composable);
            (
                module.as_str(),
                CandidateAdmissionEnvironment {
                    identities,
                    suspending,
                    composable,
                },
            )
        })
        .collect()
}

pub(super) fn recursive_reduction_profile(
    candidate: &Candidate<'_>,
    component: Option<&[usize]>,
    candidates: &[Candidate<'_>],
    composable: &HashSet<usize>,
    candidate_to_native: &HashMap<usize, usize>,
    constructor_layouts: &super::super::constructors::ApplicationLayouts,
) -> Option<ComposedCallProfile> {
    let component = component?;
    if component.iter().any(|member| !composable.contains(member)) {
        return None;
    }
    let members = component
        .iter()
        .map(|member_index| {
            let member = candidates.get(*member_index)?;
            let constructors = constructor_layouts.get(&member.core.module)?;
            let params = member
                .function
                .params
                .iter()
                .map(|parameter| {
                    native_type_with_constructors(
                        parameter.core_ty.as_ref(),
                        &parameter.ty,
                        constructors,
                    )
                })
                .collect::<Option<Vec<_>>>()?;
            Some(RecursiveReductionMember {
                module: member.core.module.clone(),
                function_name: member.function.name.clone(),
                arity: member.function.arity,
                function: *candidate_to_native.get(member_index)?,
                params,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let result = native_return_type_with_constructors(
        candidate.function,
        constructor_layouts.get(&candidate.core.module)?,
    )?;
    Some(ComposedCallProfile::recursive_component(
        &candidate.core.module,
        &candidate.function.name,
        candidate.function.arity,
        result,
        members,
    ))
}

pub(super) fn validate_composed_suspending_calls(
    modules: &[NativeModule],
    suspending: &HashSet<usize>,
    targets: &[String],
) -> Result<(), super::super::NativeIrError> {
    for module in modules {
        for function in &module.functions {
            if super::super::has_uncomposed_suspending_call(&function.body, suspending) {
                return Err(format!(
                    "error[native_ir.uncomposed_suspending_call]: `{}.{}/{}` retains an ordinary call to a suspension-capable function; targets [{}]: {:#?}",
                    function.source_module,
                    function.source_function,
                    function.source_arity,
                    targets.join(", "),
                    function.body,
                )
                .into());
            }
        }
        for continuation in &module.continuations {
            if super::super::has_uncomposed_suspending_call(&continuation.body, suspending) {
                return Err(format!(
                    "error[native_ir.uncomposed_suspending_call]: continuation {} for `{}.{}/{}` retains an ordinary call to a suspension-capable function; targets [{}]: {:#?}",
                    continuation.id,
                    continuation.source_module,
                    continuation.source_function,
                    continuation.source_arity,
                    targets.join(", "),
                    continuation.body,
                )
                .into());
            }
        }
    }
    Ok(())
}

pub(super) fn application_resolvers(
    cores: &[&CoreModule],
    candidates: &[Candidate<'_>],
    selected: &[bool],
) -> HashMap<String, HashMap<CallIdentity, usize>> {
    // Index declarations once. Copying every public symbol into every module
    // also expanded the suspension, callable-shape and reuse tables.
    let mut owners = HashMap::<&str, Vec<usize>>::new();
    let mut qualified = HashMap::<String, Vec<usize>>::new();
    for (index, candidate) in candidates.iter().enumerate() {
        if selected[index] {
            let owner = candidate.core.module.as_str();
            owners.entry(owner).or_default().push(index);
            qualified
                .entry(format!("{owner}.{}", candidate.function.name))
                .or_default()
                .push(index);
        }
    }
    cores
        .iter()
        .map(|core| {
            let mut bindings = HashMap::<CallIdentity, Option<usize>>::new();
            let mut bind = |name: &str, index: usize| {
                let key = (name.to_owned(), candidates[index].function.arity);
                bindings
                    .entry(key)
                    .and_modify(|slot| {
                        if *slot != Some(index) {
                            *slot = None;
                        }
                    })
                    .or_insert(Some(index));
            };
            // Module imports and individual imports both introduce short
            // names. Repeated imports of the same declaration are harmless.
            for import in core
                .imports
                .iter()
                .filter(|i| i.kind == CoreImportKind::Module)
            {
                for &index in owners
                    .get(import.module.as_str())
                    .into_iter()
                    .chain(qualified.get(&import.module))
                    .flatten()
                {
                    let candidate = &candidates[index];
                    if candidate.function.public && candidate.core.module != core.module {
                        bind(&candidate.function.name, index);
                    }
                }
            }

            let sources = core
                .functions
                .iter()
                .filter_map(|f| f.source.as_ref().map(|s| s.module.as_str()))
                .collect::<HashSet<_>>();
            // Keep all arities of a referenced name. Function values acquire
            // their arity from the receiving slot, sometimes after lifting.
            for name in qualified_uses(core) {
                for &index in qualified.get(&name).into_iter().flatten() {
                    let candidate = &candidates[index];
                    if candidate.function.public || sources.contains(candidate.core.module.as_str())
                    {
                        bind(&name, index);
                    }
                }
            }

            // Local bindings take precedence, even over ambiguous imports.
            for &index in owners.get(core.module.as_str()).into_iter().flatten() {
                let f = candidates[index].function;
                bindings.insert((f.name.clone(), f.arity), Some(index));
                bindings.insert(
                    (format!("{}.{}", core.module, f.name), f.arity),
                    Some(index),
                );
            }
            let resolved = bindings
                .into_iter()
                .filter_map(|(identity, index)| index.map(|index| (identity, index)))
                .collect();
            (core.module.clone(), resolved)
        })
        .collect()
}

fn qualified_uses(core: &CoreModule) -> HashSet<String> {
    let mut names = HashSet::new();
    for clause in core.functions.iter().flat_map(|f| &f.clauses) {
        let guard = clause.guard.as_ref().and_then(|g| g.core_expr.as_ref());
        for expr in guard.into_iter().chain(clause.body.core_expr.as_ref()) {
            super::dynamic_targets::walk_expressions(expr, &mut |expr| match expr {
                CoreExpr::Call { function: name, .. } | CoreExpr::Var(name)
                    if name.contains('.') =>
                {
                    names.insert(name.clone());
                }
                CoreExpr::RemoteFunRef {
                    module, function, ..
                }
                | CoreExpr::RemoteCall {
                    module, function, ..
                } => {
                    names.insert(format!("{module}.{function}"));
                }
                CoreExpr::MutableReceiverCall {
                    target: Some(target),
                    ..
                } => {
                    names.insert(format!("{}.{}", target.module, target.function));
                }
                _ => {}
            });
        }
    }
    names
}

pub(super) fn application_suspending(
    recursion: &CandidateRecursion,
    candidates: &[Candidate<'_>],
    selected: &[bool],
    resolvers: &HashMap<String, HashMap<CallIdentity, usize>>,
    callbacks: &mut dynamic_targets::CallbackFlow,
) -> (HashSet<usize>, ImmediateCalls, Vec<Vec<usize>>) {
    let mut profile_calls = vec![Vec::new(); candidates.len()];
    let mut immediate = ImmediateCalls::new(candidates.len());
    let mut suspends = vec![false; candidates.len()];
    for (index, candidate) in candidates.iter().enumerate() {
        if !selected[index] {
            continue;
        }
        let function = candidate.function;
        suspends[index] = function.native_operation.is_some() || recursion.tail_calls[index];
        if let Some(body) = function
            .clauses
            .first()
            .and_then(|clause| clause.body.core_expr.as_ref())
        {
            let resolver = &resolvers[&candidate.core.module];
            profile_calls[index] = immediate.record(index, body, resolver, |target, args| {
                callbacks.record(candidates, resolver, index, target, args);
            });
            profile_calls[index].retain(|&target| selected[target]);
            suspends[index] |= immediate.transitions[index] != 0;
        }
    }
    (
        propagate_suspensions(&immediate.targets, suspends),
        immediate,
        profile_calls,
    )
}

fn propagate_suspensions(graph: &[Vec<usize>], mut suspends: Vec<bool>) -> HashSet<usize> {
    let components = super::super::tail_position::strongly_connected_components(graph);
    // All members of a nontrivial component are recursive. Only singleton
    // components need to inspect their callees, including self calls.
    let mut representative = vec![None; graph.len()];
    for (index, component) in components.into_iter().enumerate() {
        if let Some(first) = representative[component].replace(index) {
            suspends[first] = true;
            suspends[index] = true;
        }
    }
    // Component IDs are topological, so each callee is settled before its caller.
    for index in representative.into_iter().rev().flatten() {
        if !suspends[index]
            && graph[index]
                .iter()
                .any(|&target| target == index || suspends[target])
        {
            suspends[index] = true;
        }
    }
    suspends
        .into_iter()
        .enumerate()
        .filter_map(|(index, yes)| yes.then_some(index))
        .collect()
}

#[cfg(test)]
#[test]
fn suspension_reaches_callers_in_either_order_and_stops_at_disconnected_components() {
    let graph = [
        vec![1],
        vec![2],
        vec![3],
        vec![],
        vec![3],
        vec![4],
        vec![6],
        vec![8],
        vec![9],
        vec![7],
        vec![8],
        vec![12],
        vec![],
    ];
    let mut seeds = vec![false; graph.len()];
    seeds[3] = true;
    assert_eq!(propagate_suspensions(&graph, seeds), (0..=10).collect());
}

pub(super) fn resolved_names(
    resolver: &HashMap<CallIdentity, usize>,
    selected: &HashSet<usize>,
) -> HashSet<CallIdentity> {
    resolver
        .iter()
        .filter(|(_, index)| selected.contains(index))
        .map(|(identity, _)| identity.clone())
        .collect()
}

#[cfg(test)]
#[test]
fn immediate_calls_preserve_alias_scope_multiplicity_and_recursive_closure() {
    use super::super::call_composition::MAX_COMPOSED_CALL_CONTINUATIONS as LIMIT;
    let call = |name: &str| CoreExpr::Call {
        function: name.to_owned(),
        args: vec![CoreExpr::Int(0)],
        type_args: vec![],
    };
    let owner = HashMap::from([(("run".to_string(), 1), 0)]);
    let consumer = HashMap::from([
        (("Alias.run".to_string(), 1), 0),
        (("run".to_string(), 1), 2),
        (("later".to_string(), 1), 1),
    ]);
    let mut immediate = ImmediateCalls::new(3);
    assert_eq!(immediate.record(0, &call("run"), &owner, |_, _| {}), [0]);
    let mut resolved = Vec::new();
    let profile_calls = immediate.record(
        1,
        &CoreExpr::Tuple(vec![
            call("Alias.run"),
            call("run"),
            call("Alias.run"),
            CoreExpr::Lam {
                params: vec![],
                parameter_types: vec![],
                body: Box::new(CoreExpr::Lam {
                    params: vec![],
                    parameter_types: vec![],
                    body: Box::new(call("later")),
                }),
            },
        ]),
        &consumer,
        |target, args| resolved.push((target, args.len())),
    );
    assert_eq!(resolved, [(0, 1), (2, 1), (0, 1), (1, 1)]);
    assert_eq!(
        immediate.reuse,
        [
            ReuseScope::Direct,
            ReuseScope::DefinesCallable,
            ReuseScope::Blocked
        ]
    );
    assert_eq!(profile_calls, [0, 1, 2]);
    assert_eq!(immediate.targets[1], [0, 0, 2]);
    let recursive = CandidateRecursion {
        components: vec![Some(vec![0]), None, None],
        tail_calls: vec![true, false, false],
    };
    let admits = |calls: &ImmediateCalls, active: &[usize]| {
        calls.composable_candidates(&recursive, &active.iter().copied().collect(), &[1, 0, 2])
    };
    assert_eq!(admits(&immediate, &[0]), HashSet::from([0, 1]));
    assert_eq!(admits(&immediate, &[0, 2]), HashSet::from([0]));
    immediate.transitions[2] = 1;
    assert_eq!(admits(&immediate, &[0, 2]), HashSet::from([0, 1, 2]));
    immediate.transitions[1] = LIMIT - 3;
    assert_eq!(
        immediate.dependencies(1, &HashSet::from([0, 2])),
        Some(vec![0, 2])
    );
    immediate.transitions[1] += 1;
    assert_eq!(immediate.dependencies(1, &HashSet::from([0, 2])), None);
}

#[cfg(test)]
#[test]
fn recursive_admission_waits_for_shared_external_targets_and_requires_evidence() {
    let mut immediate = ImmediateCalls {
        targets: vec![vec![1, 2], vec![0, 2], vec![], vec![0], vec![4]],
        transitions: vec![0; 5],
        reuse: Vec::new(),
    };
    let mut recursion = CandidateRecursion {
        components: vec![Some(vec![0, 1]), Some(vec![0, 1]), None, None, None],
        tail_calls: vec![false; 5],
    };
    let active = (0..5).collect();
    let order = [4, 3, 2, 0, 1];
    assert!(immediate
        .composable_candidates(&recursion, &active, &order)
        .is_empty());
    immediate.transitions[2] = 1;
    assert_eq!(
        immediate.composable_candidates(&recursion, &active, &order),
        HashSet::from([0, 1, 2, 3])
    );
    recursion.components.fill(None);
    assert_eq!(
        immediate.composable_candidates(&recursion, &active, &order),
        HashSet::from([2])
    );
}

#[cfg(test)]
#[test]
fn recursive_admission_propagates_through_long_reverse_chains() {
    let size = 20_000;
    let mut targets = (0..size - 1).map(|i| vec![i, i + 1]).collect::<Vec<_>>();
    targets.push(vec![size - 1]);
    let immediate = ImmediateCalls {
        targets,
        transitions: vec![0; size],
        reuse: Vec::new(),
    };
    let recursion = CandidateRecursion {
        components: (0..size).map(|i| Some(vec![i])).collect(),
        tail_calls: vec![true; size],
    };
    let active = (0..size).collect();
    let order = (0..size).collect::<Vec<_>>();
    assert_eq!(
        immediate.composable_candidates(&recursion, &active, &order),
        active
    );
}

#[cfg(test)]
#[test]
fn recursion_inventory_preserves_module_selection_and_ambiguous_evidence() {
    use crate::terlan_hir::resolve_syntax_module_output;
    use crate::terlan_syntax::parse_module_as_syntax_output;
    use crate::terlan_typeck::lower_syntax_module_output_to_core;
    let syntax = parse_module_as_syntax_output(
        "module mutual.
         pub even(n: Int): Bool -> if { n > 0 -> odd(n - 1); true -> true }.
         pub odd(n: Int): Bool -> if { n > 0 -> even(n - 1); true -> false }.",
    )
    .expect("recursive source");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let first = lower_syntax_module_output_to_core(&syntax, &resolved);
    let mut second = first.clone();
    second.module = "other".into();
    let collect = |second: &CoreModule, selected: &[bool]| {
        let candidates = [&first, second]
            .into_iter()
            .flat_map(|core| {
                core.functions
                    .iter()
                    .map(move |function| Candidate { core, function })
            })
            .collect::<Vec<_>>();
        CandidateRecursion::collect(&candidates, selected)
    };
    let all = collect(&second, &[true; 4]);
    assert_eq!(all.tail_calls, [true; 4]);
    assert_eq!(
        all.components,
        [
            Some(vec![0, 1]),
            Some(vec![0, 1]),
            Some(vec![2, 3]),
            Some(vec![2, 3])
        ]
    );
    let partial = collect(&second, &[true, true, false, true]);
    assert_eq!(&partial.components[2..], &[None, None]);
    let function = &second.functions[0];
    let proof = second
        .termination
        .function(&function.name, function.arity)
        .unwrap()
        .clone();
    second.termination.functions.extend([proof.clone(), proof]);
    let ambiguous = collect(&second, &[true; 4]);
    assert_eq!(ambiguous.tail_calls, [true, true, false, true]);
    assert_eq!(ambiguous.components[2], None);
    assert_eq!(ambiguous.components[0], Some(vec![0, 1]));
}

#[cfg(test)]
#[test]
fn unresolved_calls_block_reuse_across_deferred_scopes() {
    let deferred = |body| CoreExpr::Lam {
        params: vec![],
        parameter_types: vec![],
        body: Box::new(body),
    };
    let remote = CoreExpr::RemoteCall {
        module: "__receiver__".into(),
        function: "read".into(),
        type_args: vec![],
        args: vec![],
    };
    let command = CoreExpr::MutableReceiverCall {
        receiver: Box::new(CoreExpr::Var("iterator".to_string())),
        method: "next".to_string(),
        target: None,
        type_args: vec![],
        args: vec![],
        effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
    };
    let mut calls = ImmediateCalls::new(3);
    let empty = HashMap::new();
    calls.record(0, &deferred(deferred(remote.clone())), &empty, |_, _| {});
    calls.record(
        1,
        &CoreExpr::Tuple(vec![remote, deferred(CoreExpr::Int(0))]),
        &empty,
        |_, _| {},
    );
    calls.record(2, &deferred(command), &empty, |_, _| {});
    assert_eq!(calls.reuse, [ReuseScope::Blocked; 3]);
}

#[cfg(test)]
#[test]
fn nested_invocations_require_targets_in_either_definition_order() {
    let invocation = || CoreExpr::FunctionCall {
        callee: Box::new(CoreExpr::Var("callback".into())),
        args: vec![],
    };
    let deferred = |body| CoreExpr::Lam {
        params: vec![],
        parameter_types: vec![],
        body: Box::new(body),
    };
    let named = || CoreExpr::RemoteFunRef {
        module: "app.Provider".into(),
        function: "read".into(),
        arity: 0,
    };
    let mut calls = ImmediateCalls::new(4);
    for (index, body) in [
        named(),
        deferred(deferred(invocation())),
        CoreExpr::Tuple(vec![invocation(), named()]),
        CoreExpr::Tuple(vec![named(), invocation()]),
    ]
    .iter()
    .enumerate()
    {
        calls.record(index, body, &HashMap::new(), |_, _| {});
    }
    assert_eq!(
        calls.reuse,
        [
            ReuseScope::DefinesCallable,
            ReuseScope::Dynamic,
            ReuseScope::Dynamic,
            ReuseScope::Dynamic
        ]
    );
    assert_eq!(calls.transitions, [0, 0, 1, 1]);
}
