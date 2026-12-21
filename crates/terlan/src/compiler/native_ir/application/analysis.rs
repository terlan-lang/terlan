//! Application-wide suspension and composition analysis.

use super::*;

pub(super) fn merge_dynamic_call_profile(
    profiles: &mut super::super::call_composition::DynamicCallProfiles,
    signature: super::super::call_composition::DynamicCallSignature,
    export_id: u64,
    source: String,
    incoming: ComposedCallProfile,
) -> Result<bool, super::super::NativeIrError> {
    let targets = profiles.entry(signature).or_default();
    if let Some(existing) = targets
        .iter_mut()
        .find(|target| target.export_id == export_id)
    {
        if existing.profile == incoming {
            return Ok(false);
        }
        existing.profile = incoming;
        return Ok(true);
    }
    targets.push(super::super::call_composition::DynamicTargetProfile {
        export_id,
        source,
        profile: incoming,
    });
    targets.sort_by_key(|target| target.export_id);
    Ok(true)
}

pub(super) fn application_composable_candidates(
    candidates: &[Candidate<'_>],
    selected: &[bool],
    resolvers: &HashMap<String, HashMap<CallIdentity, usize>>,
    suspending: &HashSet<usize>,
) -> HashSet<usize> {
    let suspending_names_by_module = resolvers
        .iter()
        .map(|(module, resolver)| (module.as_str(), resolved_names(resolver, suspending)))
        .collect::<HashMap<_, _>>();
    let mut aliases_by_candidate = vec![Vec::new(); candidates.len()];
    for (module, resolver) in resolvers {
        for (identity, candidate) in resolver {
            if let Some(aliases) = aliases_by_candidate.get_mut(*candidate) {
                aliases.push((module.as_str(), identity.clone()));
            }
        }
    }
    let mut composable_names_by_module = resolvers
        .keys()
        .map(|module| (module.as_str(), HashSet::new()))
        .collect::<HashMap<_, HashSet<CallIdentity>>>();
    let mut composable_candidates = HashSet::new();
    let mut registered_names = HashSet::new();
    loop {
        let before = composable_candidates.len();
        for (candidate_index, candidate) in candidates.iter().enumerate() {
            if !selected[candidate_index] || composable_candidates.contains(&candidate_index) {
                continue;
            }
            let suspending_names = &suspending_names_by_module[candidate.core.module.as_str()];
            let composable_names = &composable_names_by_module[candidate.core.module.as_str()];
            let Some(body) = candidate
                .function
                .clauses
                .first()
                .and_then(|clause| clause.body.core_expr.as_ref())
            else {
                continue;
            };
            if is_composable_suspending_body(body, suspending_names, composable_names) {
                composable_candidates.insert(candidate_index);
                register_composable_names(
                    candidate_index,
                    &aliases_by_candidate,
                    &mut composable_names_by_module,
                );
                registered_names.insert(candidate_index);
            }
        }
        admit_recursive_reduction_components(
            candidates,
            selected,
            &suspending_names_by_module,
            &aliases_by_candidate,
            &composable_names_by_module,
            &mut composable_candidates,
        );
        for candidate_index in 0..candidates.len() {
            if composable_candidates.contains(&candidate_index)
                && registered_names.insert(candidate_index)
            {
                register_composable_names(
                    candidate_index,
                    &aliases_by_candidate,
                    &mut composable_names_by_module,
                );
            }
        }
        if composable_candidates.len() == before {
            return composable_candidates;
        }
    }
}

fn register_composable_names<'a>(
    candidate: usize,
    aliases_by_candidate: &[Vec<(&'a str, CallIdentity)>],
    names_by_module: &mut HashMap<&'a str, HashSet<CallIdentity>>,
) {
    for (module, identity) in &aliases_by_candidate[candidate] {
        names_by_module
            .get_mut(module)
            .expect("candidate alias module has a composable-name registry")
            .insert(identity.clone());
    }
}

pub(super) fn recursive_reduction_component(
    candidate_index: usize,
    candidates: &[Candidate<'_>],
    selected: &[bool],
) -> Option<Vec<usize>> {
    let candidate = candidates.get(candidate_index)?;
    let evidence = candidate
        .core
        .termination
        .function(&candidate.function.name, candidate.function.arity);
    if candidate.function.name.starts_with("$aot_generic_") {
        let body = candidate
            .function
            .clauses
            .first()
            .and_then(|clause| clause.body.core_expr.as_ref())?;
        let mut self_recursive = false;
        let source_name = candidate
            .function
            .name
            .strip_prefix("$aot_generic_")
            .and_then(|name| name.rsplit_once('_').map(|(source, _)| source));
        super::dynamic_targets::walk_calls(body, &mut |function, args| {
            if (function == candidate.function.name || source_name == Some(function))
                && args.len() == candidate.function.arity
            {
                self_recursive = true;
            }
        });
        if self_recursive && selected.get(candidate_index) == Some(&true) {
            return Some(vec![candidate_index]);
        }
    }
    let evidence = evidence?;
    if evidence.component.is_empty() || evidence.recursive_calls.is_empty() {
        return None;
    }
    let component_names = evidence.component.iter().cloned().collect::<HashSet<_>>();
    let mut members = candidates
        .iter()
        .enumerate()
        .filter(|(index, member)| {
            selected[*index]
                && member.core.module == candidate.core.module
                && component_names.contains(&format!(
                    "{}/{}",
                    member.function.name, member.function.arity
                ))
        })
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    members.sort_unstable();
    members.dedup();
    (members.len() == component_names.len()).then_some(members)
}

pub(super) fn admit_recursive_reduction_components(
    candidates: &[Candidate<'_>],
    selected: &[bool],
    suspending_names_by_module: &HashMap<&str, HashSet<CallIdentity>>,
    aliases_by_candidate: &[Vec<(&str, CallIdentity)>],
    composable_names_by_module: &HashMap<&str, HashSet<CallIdentity>>,
    composable: &mut HashSet<usize>,
) {
    for candidate_index in 0..candidates.len() {
        let Some(members) = recursive_reduction_component(candidate_index, candidates, selected)
        else {
            continue;
        };
        if members
            .first()
            .is_some_and(|first| *first != candidate_index)
        {
            continue;
        }
        let admitted = members.iter().all(|member_index| {
            let member = &candidates[*member_index];
            let Some(body) = member
                .function
                .clauses
                .first()
                .and_then(|clause| clause.body.core_expr.as_ref())
            else {
                return false;
            };
            let suspending_names = &suspending_names_by_module[member.core.module.as_str()];
            let mut composable_names =
                composable_names_by_module[member.core.module.as_str()].clone();
            for component_member in &members {
                composable_names.extend(
                    aliases_by_candidate[*component_member]
                        .iter()
                        .filter(|(module, _)| *module == member.core.module)
                        .map(|(_, identity)| identity.clone()),
                );
            }
            is_composable_suspending_body(body, suspending_names, &composable_names)
        });
        if admitted {
            composable.extend(members);
        }
    }
}

/// Resolver projections shared by every candidate declared in one module.
pub(super) struct CandidateAdmissionEnvironment<'a> {
    pub(super) identities: Vec<(&'a str, usize)>,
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
            let composable = resolver
                .iter()
                .filter(|(_, candidate)| composable.contains(candidate))
                .map(|(identity, _)| identity.clone())
                .collect();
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
    candidates: &[Candidate<'_>],
    selected: &[bool],
    resolvers: &HashMap<String, HashMap<CallIdentity, usize>>,
) -> HashSet<usize> {
    let call_graph = candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            if !selected[index] {
                return Vec::new();
            }
            let mut calls = Vec::new();
            if let Some(body) = candidate
                .function
                .clauses
                .first()
                .and_then(|clause| clause.body.core_expr.as_ref())
            {
                let resolver = &resolvers[&candidate.core.module];
                super::dynamic_targets::walk_immediate_calls(body, &mut |function, args| {
                    if let Some(target) = resolver.get(&(function.to_string(), args.len())) {
                        calls.push(*target);
                    }
                });
            }
            calls.sort_unstable();
            calls.dedup();
            calls
        })
        .collect::<Vec<_>>();
    let components = super::super::tail_position::strongly_connected_components(&call_graph);
    let mut component_sizes = vec![0_usize; components.len()];
    for component in &components {
        component_sizes[*component] = component_sizes[*component].saturating_add(1);
    }
    let recursive = call_graph
        .iter()
        .enumerate()
        .map(|(index, calls)| {
            component_sizes[components[index]] > 1 || calls.binary_search(&index).is_ok()
        })
        .collect::<Vec<_>>();
    let mut suspending = candidates
        .iter()
        .enumerate()
        .filter(|(index, candidate)| {
            selected[*index]
                && (recursive[*index]
                    || candidate.function.native_operation.is_some()
                    || candidate
                        .function
                        .clauses
                        .first()
                        .and_then(|clause| clause.body.core_expr.as_ref())
                        .is_some_and(contains_process_yield)
                    || candidate
                        .core
                        .termination
                        .function(&candidate.function.name, candidate.function.arity)
                        .is_some_and(|evidence| {
                            evidence
                                .recursive_calls
                                .iter()
                                .any(|edge| edge.tail_position)
                        }))
        })
        .map(|(index, _)| index)
        .collect::<HashSet<_>>();
    loop {
        let before = suspending.len();
        for (index, candidate) in candidates.iter().enumerate() {
            if !selected[index] || suspending.contains(&index) {
                continue;
            }
            let resolver = &resolvers[&candidate.core.module];
            if candidate
                .function
                .clauses
                .first()
                .and_then(|clause| clause.body.core_expr.as_ref())
                .is_some_and(|body| expr_calls_selected(body, resolver, &suspending))
            {
                suspending.insert(index);
            }
        }
        if suspending.len() == before {
            return suspending;
        }
    }
}

pub(super) fn expr_calls_selected(
    expr: &CoreExpr,
    resolver: &HashMap<CallIdentity, usize>,
    selected: &HashSet<usize>,
) -> bool {
    match expr {
        CoreExpr::Call { function, args, .. } => {
            resolver
                .get(&(function.clone(), args.len()))
                .is_some_and(|index| selected.contains(index))
                || args
                    .iter()
                    .any(|arg| expr_calls_selected(arg, resolver, selected))
        }
        // An owned closure can resolve to any admitted callable. Treat its
        // enclosing function as suspending so generated callers always carry
        // a transition buffer and can forward the selected target's result.
        CoreExpr::FunctionCall { .. } => true,
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => items
            .iter()
            .any(|item| expr_calls_selected(item, resolver, selected)),
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        } => {
            expr_calls_selected(head, resolver, selected)
                || expr_calls_selected(tail, resolver, selected)
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            expr_calls_selected(expr, resolver, selected)
                || generators
                    .iter()
                    .any(|generator| expr_calls_selected(&generator.source, resolver, selected))
                || guards
                    .iter()
                    .any(|guard| expr_calls_selected(guard, resolver, selected))
        }
        CoreExpr::Map(fields) => fields
            .iter()
            .any(|field| expr_calls_selected(&field.value, resolver, selected)),
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            fields
                .iter()
                .any(|field| expr_calls_selected(&field.value, resolver, selected))
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            expr_calls_selected(base, resolver, selected)
                || fields
                    .iter()
                    .any(|field| expr_calls_selected(&field.value, resolver, selected))
        }
        CoreExpr::FieldAccess { base, .. } | CoreExpr::RecordAccess { base, .. } => {
            expr_calls_selected(base, resolver, selected)
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            args.iter()
                .any(|arg| expr_calls_selected(arg, resolver, selected))
                || expr_calls_selected(record, resolver, selected)
        }
        CoreExpr::RemoteCall { args, .. } => args
            .iter()
            .any(|arg| expr_calls_selected(arg, resolver, selected)),
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            expr_calls_selected(receiver, resolver, selected)
                || args
                    .iter()
                    .any(|arg| expr_calls_selected(arg, resolver, selected))
        }
        CoreExpr::ConstructorCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => args
            .iter()
            .any(|arg| expr_calls_selected(arg, resolver, selected)),
        CoreExpr::UnaryOp { operand, .. } | CoreExpr::Cast { expr: operand, .. } => {
            expr_calls_selected(operand, resolver, selected)
        }
        CoreExpr::BinaryOp { left, right, .. } => {
            expr_calls_selected(left, resolver, selected)
                || expr_calls_selected(right, resolver, selected)
        }
        CoreExpr::Let { bindings, body } => {
            bindings
                .iter()
                .any(|binding| expr_calls_selected(&binding.value, resolver, selected))
                || expr_calls_selected(body, resolver, selected)
        }
        CoreExpr::If { clauses } => clauses.iter().any(|clause| {
            expr_calls_selected(&clause.condition, resolver, selected)
                || expr_calls_selected(&clause.body, resolver, selected)
        }),
        CoreExpr::Case { scrutinee, clauses } => {
            expr_calls_selected(scrutinee, resolver, selected)
                || clauses.iter().any(|clause| {
                    clause
                        .guard
                        .as_ref()
                        .is_some_and(|guard| expr_calls_selected(guard, resolver, selected))
                        || expr_calls_selected(&clause.body, resolver, selected)
                })
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            expr_calls_selected(body, resolver, selected)
                || of_clauses.iter().chain(catch_clauses).any(|clause| {
                    clause
                        .guard
                        .as_ref()
                        .is_some_and(|guard| expr_calls_selected(guard, resolver, selected))
                        || expr_calls_selected(&clause.body, resolver, selected)
                })
                || after_clause.as_ref().is_some_and(|after| {
                    expr_calls_selected(&after.trigger, resolver, selected)
                        || expr_calls_selected(&after.body, resolver, selected)
                })
        }
        // Creating a closure does not execute its body. The lifted callable is
        // classified independently when closure conversion lowers it.
        CoreExpr::Lam { .. } => false,
        CoreExpr::SqlQuery { parameters, .. } => parameters
            .iter()
            .any(|parameter| expr_calls_selected(parameter, resolver, selected)),
        _ => false,
    }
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
mod composable_name_registry_test {
    use super::*;

    #[test]
    fn admitted_candidate_registers_every_visible_alias_once() {
        let aliases = vec![vec![
            ("owner", ("run".to_string(), 1)),
            ("consumer", ("Alias.run".to_string(), 1)),
        ]];
        let mut names = HashMap::from([("owner", HashSet::new()), ("consumer", HashSet::new())]);

        register_composable_names(0, &aliases, &mut names);
        register_composable_names(0, &aliases, &mut names);

        assert_eq!(names["owner"], HashSet::from([("run".to_string(), 1)]));
        assert_eq!(
            names["consumer"],
            HashSet::from([("Alias.run".to_string(), 1)])
        );
    }
}
