//! Reachability pruning for uninstantiated generic standard-library exports.
//!
//! A source-level generic library declaration is a template, not an executable
//! native ABI. The application image retains it only when a concrete native
//! function reaches it, in which case ordinary admission emits the loud
//! diagnostic instead of silently manufacturing a dynamic compatibility ABI.

use std::collections::{HashMap, HashSet, VecDeque};

use terlan_native_planning::ProviderIndex;

use super::QualifiedFunctionIdentity as FunctionKey;
use crate::terlan_typeck::{
    CoreExport, CoreExportKind, CoreExpr, CoreIntrinsicId, CoreModule, CorePattern,
};

/// Incremental whole-application call graph for bounded-memory native linking.
///
/// Module surfaces are collected before function bodies so call resolution has
/// the same complete provider inventory as the in-memory linker. Function
/// edges can then be collected one deserialized module at a time.
#[derive(Default)]
pub(crate) struct ApplicationReachabilityGraph {
    providers: ProviderIndex,
    edges: HashMap<FunctionKey, HashSet<FunctionKey>>,
    reachable: Option<HashSet<FunctionKey>>,
}

impl ApplicationReachabilityGraph {
    /// Adds callable, constructor, receiver, and trait-dispatch surfaces.
    pub(crate) fn add_module_surface(&mut self, core: &CoreModule) {
        let cores = [core];
        self.providers.extend(provider_keys(&cores));
        add_constructor_edges(&cores, &mut self.edges);
    }

    /// Adds body-derived edges after every application surface is known.
    pub(crate) fn add_module_calls(&mut self, core: &CoreModule) {
        for function in &core.functions {
            let caller = (core.module.clone(), function.name.clone(), function.arity);
            self.edges
                .entry(caller)
                .or_default()
                .extend(collect_function_calls(function, core, &self.providers));
        }
    }

    /// Resolves the transitive callable closure from exact executable roots.
    pub(crate) fn resolve_roots(
        &mut self,
        roots: &[(String, String, usize)],
    ) -> super::NativeIrResult<()> {
        for root in roots {
            if !self.providers.contains(root) {
                return Err(format!(
                    "error[native_ir.application_root]: missing executable root `{}.{}/{}`",
                    root.0, root.1, root.2
                )
                .into());
            }
        }
        let mut reachable = roots.iter().cloned().collect::<HashSet<_>>();
        let mut queue = roots.iter().cloned().collect::<VecDeque<_>>();
        while let Some(caller) = queue.pop_front() {
            for callee in self.edges.get(&caller).into_iter().flatten() {
                if reachable.insert(callee.clone()) {
                    queue.push_back(callee.clone());
                }
            }
        }
        self.reachable = Some(reachable);
        Ok(())
    }

    /// Removes function bodies outside the previously resolved root closure.
    pub(crate) fn prune_module(&self, core: &mut CoreModule) {
        let reachable = self
            .reachable
            .as_ref()
            .expect("application reachability roots must be resolved before pruning");
        retain_module_function_roots(core, reachable);
    }
}

mod trait_methods;

#[cfg(test)]
#[path = "open_std_pruning_test.rs"]
#[cfg(test)]
mod open_std_pruning_test;

/// Retains the same-module function closure reachable from selected entrypoints.
///
/// Test compilation type-checks the complete source module, but its native
/// image only needs selected `@test` exports and the local helpers they call.
/// Compiler-only declarations such as router manifest builders therefore stay
/// visible to the frontend without becoming fake runtime dependencies.
#[cfg(test)]
pub(crate) fn prune_module_to_function_roots(core: &mut CoreModule, roots: &[&str]) {
    let core_refs = [&*core];
    let providers = providers(&core_refs);
    let mut edges = HashMap::<FunctionKey, HashSet<FunctionKey>>::new();
    add_constructor_edges(&core_refs, &mut edges);
    for function in &core.functions {
        let caller = (core.module.clone(), function.name.clone(), function.arity);
        let calls = collect_function_calls(function, core, &providers);
        edges.entry(caller).or_default().extend(calls);
    }
    let root_names = roots.iter().copied().collect::<HashSet<_>>();
    let mut reachable = edges
        .keys()
        .filter(|(_, name, arity)| *arity == 0 && root_names.contains(name.as_str()))
        .cloned()
        .collect::<HashSet<_>>();
    let mut queue = reachable.iter().cloned().collect::<VecDeque<_>>();
    while let Some(caller) = queue.pop_front() {
        for callee in edges.get(&caller).into_iter().flatten() {
            if reachable.insert(callee.clone()) {
                queue.push_back(callee.clone());
            }
        }
    }
    let _ = core_refs;
    core.functions.retain(|function| {
        reachable.contains(&(core.module.clone(), function.name.clone(), function.arity))
    });
    core.exports.retain(|export| {
        let CoreExportKind::Function { arity } = export.kind else {
            return true;
        };
        reachable.contains(&(core.module.clone(), export.name.clone(), arity))
    });
}

/// Retains one closed application function graph from exact executable roots.
///
/// All modules remain available for nominal types and constructor layouts, but
/// dead declarations are not manufactured into runtime exports. Frontend
/// checking has already validated the complete source set before this native
/// linker step.
pub(crate) fn prune_application_to_function_roots(
    cores: &mut [CoreModule],
    roots: &[(String, String, usize)],
) -> super::NativeIrResult<()> {
    let core_refs = cores.iter().collect::<Vec<_>>();
    let reachable = application_reachable_function_roots(&core_refs, roots)?;
    drop(core_refs);
    retain_application_function_roots(cores, &reachable);
    expose_executable_roots(cores, roots);
    Ok(())
}

/// Publishes explicit image entrypoints without changing source visibility.
///
/// Test functions may be private to their module. Rooted native compilation
/// still needs an ABI export to invoke each selected test from the runner.
fn expose_executable_roots(cores: &mut [CoreModule], roots: &[(String, String, usize)]) {
    for (module, name, arity) in roots {
        let Some(core) = cores
            .iter_mut()
            .find(|core| core.module.as_str() == module.as_str())
        else {
            continue;
        };
        let Some(function) = core
            .functions
            .iter_mut()
            .find(|function| function.name.as_str() == name.as_str() && function.arity == *arity)
        else {
            continue;
        };
        function.public = true;
        if core.exports.iter().any(|export| {
            export.name.as_str() == name.as_str()
                && matches!(export.kind, CoreExportKind::Function { arity: value } if value == *arity)
        }) {
            continue;
        }
        core.exports.push(CoreExport {
            name: name.clone(),
            kind: CoreExportKind::Function { arity: *arity },
        });
    }
}

/// Builds a rooted CoreIR closure without cloning dead function bodies.
pub(crate) fn rooted_application_to_function_roots(
    cores: &[&CoreModule],
    roots: &[(String, String, usize)],
) -> super::NativeIrResult<Vec<CoreModule>> {
    let reachable = application_reachable_function_roots(cores, roots)?;
    Ok(cores
        .iter()
        .map(|core| CoreModule {
            schema: core.schema.clone(),
            module: core.module.clone(),
            source: core.source.clone(),
            imports: core.imports.clone(),
            selected_function_imports: core.selected_function_imports.clone(),
            exports: core
                .exports
                .iter()
                .filter(|export| {
                    let CoreExportKind::Function { arity } = export.kind else {
                        return true;
                    };
                    reachable.contains(&(core.module.clone(), export.name.clone(), arity))
                })
                .cloned()
                .collect(),
            types: core.types.clone(),
            functions: core
                .functions
                .iter()
                .filter(|function| {
                    reachable.contains(&(
                        core.module.clone(),
                        function.name.clone(),
                        function.arity,
                    ))
                })
                .cloned()
                .collect(),
            constructors: core.constructors.clone(),
            templates: core.templates.clone(),
            trait_types: core.trait_types.clone(),
            trait_conformances: core.trait_conformances.clone(),
            binding_identities: core.binding_identities.clone(),
            termination: core.termination.clone(),
            metadata: core.metadata.clone(),
            interface: core.interface.clone(),
        })
        .collect())
}

fn application_reachable_function_roots(
    cores: &[&CoreModule],
    roots: &[(String, String, usize)],
) -> super::NativeIrResult<HashSet<FunctionKey>> {
    let mut graph = ApplicationReachabilityGraph::default();
    for core in cores {
        graph.add_module_surface(core);
    }
    for core in cores {
        graph.add_module_calls(core);
    }
    graph.resolve_roots(roots)?;
    Ok(graph
        .reachable
        .expect("resolved application graph contains a reachable closure"))
}

fn retain_application_function_roots(cores: &mut [CoreModule], reachable: &HashSet<FunctionKey>) {
    for core in cores {
        retain_module_function_roots(core, reachable);
    }
}

fn retain_module_function_roots(core: &mut CoreModule, reachable: &HashSet<FunctionKey>) {
    core.functions.retain(|function| {
        reachable.contains(&(core.module.clone(), function.name.clone(), function.arity))
    });
    core.exports.retain(|export| {
        let CoreExportKind::Function { arity } = export.kind else {
            return true;
        };
        reachable.contains(&(core.module.clone(), export.name.clone(), arity))
    });
}

/// Removes functions that have no path from an executable application root.
///
/// Receiver and trait selection can conservatively retain application methods
/// during early rooting. Pruning only their `std.*` dependencies here would
/// leave an internally inconsistent image: the dead method would survive while
/// a call in its body no longer had a provider. The late executable graph must
/// therefore be closed on both sides of every edge.
pub(super) fn prune_unreachable_open_std_functions(cores: &mut [CoreModule]) {
    let core_refs = cores.iter().collect::<Vec<_>>();
    let providers = providers(&core_refs);
    let mut edges = HashMap::<FunctionKey, HashSet<FunctionKey>>::new();
    add_constructor_edges(&core_refs, &mut edges);
    for core in cores.iter() {
        for function in &core.functions {
            let caller = (core.module.clone(), function.name.clone(), function.arity);
            let calls = collect_function_calls(function, core, &providers);
            edges.entry(caller).or_default().extend(calls);
        }
    }

    let executable_root_modules = cores
        .iter()
        .filter(|core| {
            core.functions
                .iter()
                .any(|function| function.name == "main" && function.arity == 0)
        })
        .map(|core| core.module.as_str())
        .collect::<HashSet<_>>();
    let explicit_root_modules = cores
        .iter()
        .filter(|core| {
            core.module != "std.test.Test"
                && (core.module.ends_with("Test")
                    || core.source.source_path.as_deref().is_some_and(|path| {
                        path.ends_with("Test.terl")
                            || path.starts_with("tests/")
                            || path.contains("/tests/")
                    }))
        })
        .map(|core| core.module.as_str())
        .collect::<HashSet<_>>();
    let root_modules = if !executable_root_modules.is_empty() {
        executable_root_modules
    } else if explicit_root_modules.is_empty() {
        let application_roots = cores
            .iter()
            .filter(|core| !core.module.starts_with("std.") || core.module.ends_with(".Main"))
            .map(|core| core.module.as_str())
            .collect::<HashSet<_>>();
        if application_roots.is_empty() {
            cores
                .iter()
                .map(|core| core.module.as_str())
                .collect::<HashSet<_>>()
        } else {
            application_roots
        }
    } else {
        explicit_root_modules
    };
    let mut reachable = edges
        .keys()
        .filter(|key| root_modules.contains(key.0.as_str()))
        .cloned()
        .collect::<HashSet<_>>();
    let mut queue = reachable.iter().cloned().collect::<VecDeque<_>>();
    while let Some(caller) = queue.pop_front() {
        for callee in edges.get(&caller).into_iter().flatten() {
            if reachable.insert(callee.clone()) {
                queue.push_back(callee.clone());
            }
        }
    }

    let prunable = edges.keys().cloned().collect::<HashSet<_>>();
    let pruned = prunable
        .difference(&reachable)
        .cloned()
        .collect::<HashSet<FunctionKey>>();
    drop(core_refs);
    for core in cores {
        core.functions.retain(|function| {
            !pruned.contains(&(core.module.clone(), function.name.clone(), function.arity))
        });
        core.exports.retain(|export| {
            let CoreExportKind::Function { arity } = export.kind else {
                return true;
            };
            !pruned.contains(&(core.module.clone(), export.name.clone(), arity))
        });
    }
}

/// Inventories every local and public imported provider used by call lookup.
fn provider_keys(cores: &[&CoreModule]) -> Vec<FunctionKey> {
    cores
        .iter()
        .flat_map(|core| {
            core.functions
                .iter()
                .map(|function| (core.module.clone(), function.name.clone(), function.arity))
                .chain(
                    core.constructors
                        .iter()
                        .filter(|constructor| constructor.implementation.is_some())
                        .map(|constructor| {
                            (core.module.clone(), constructor_node(&constructor.name), 0)
                        }),
                )
        })
        .chain(trait_methods::providers(cores))
        .collect()
}

fn providers(cores: &[&CoreModule]) -> ProviderIndex {
    let mut providers = ProviderIndex::default();
    providers.extend(provider_keys(cores));
    providers
}

/// Constructor invocation is a graph node, not a physical-layout dependency.
fn constructor_node(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((module, name)) => format!("{module}.$constructor:{name}"),
        None => format!("$constructor:{name}"),
    }
}

fn add_constructor_edges(
    cores: &[&CoreModule],
    edges: &mut HashMap<FunctionKey, HashSet<FunctionKey>>,
) {
    trait_methods::add_edges(cores, edges);
    for core in cores {
        // Receiver syntax is not a bare function import. Preserve declared
        // candidates until checked receiver types select an exact callable.
        for function in core
            .functions
            .iter()
            .filter(|function| function.receiver_method)
        {
            edges
                .entry(("__receiver__".into(), function.name.clone(), function.arity))
                .or_default()
                .insert((core.module.clone(), function.name.clone(), function.arity));
        }
        for constructor in &core.constructors {
            let Some(implementation) = &constructor.implementation else {
                continue;
            };
            let calls = edges
                .entry((core.module.clone(), constructor_node(&constructor.name), 0))
                .or_default();
            for function in &core.functions {
                if function.name == implementation.function
                    || implementation
                        .defaults
                        .iter()
                        .flatten()
                        .any(|default| *default == function.name)
                {
                    calls.insert((core.module.clone(), function.name.clone(), function.arity));
                }
            }
        }
    }
}

fn resolve_call(
    caller: &CoreModule,
    imported: &HashSet<&str>,
    name: &str,
    arity: usize,
    providers: &ProviderIndex,
) -> Option<FunctionKey> {
    resolve_scoped_call(&caller.module, imported, name, arity, providers)
}

fn resolve_scoped_call(
    caller_module: &str,
    imported: &HashSet<&str>,
    name: &str,
    arity: usize,
    providers: &ProviderIndex,
) -> Option<FunctionKey> {
    providers.resolve_scoped(caller_module, imported, name, arity)
}

fn resolve_remote(
    module: &str,
    function: &str,
    arity: usize,
    providers: &ProviderIndex,
) -> Option<FunctionKey> {
    providers.resolve_remote(module, function, arity)
}

/// Collects direct calls and lexically free named callback values. A local
/// parameter or pattern binding must never create an edge to an imported
/// function with the same spelling (for example a parameter named `timer`).
fn collect_function_calls(
    function: &crate::terlan_typeck::CoreFunction,
    caller: &CoreModule,
    providers: &ProviderIndex,
) -> HashSet<FunctionKey> {
    let mut calls = HashSet::new();
    let imported = caller
        .imports
        .iter()
        .map(|import| import.module.as_str())
        .collect::<HashSet<_>>();
    for clause in &function.clauses {
        for pattern in clause.core_patterns.iter().flatten() {
            collect_pattern_dependencies(pattern, caller, &imported, providers, &mut calls);
        }
        let guard = clause
            .guard
            .as_ref()
            .and_then(|guard| guard.core_expr.as_ref());
        for expr in guard.into_iter().chain(clause.body.core_expr.as_ref()) {
            collect_calls(expr, caller, &imported, providers, &mut calls);
            let free = super::expression::free_variables_with_bindings(
                expr,
                function
                    .params
                    .iter()
                    .map(|parameter| parameter.name.clone()),
                clause.core_patterns.iter().flatten(),
            );
            for name in free {
                collect_function_value_candidates(caller, &imported, &name, providers, &mut calls);
            }
        }
    }
    calls
}

fn collect_calls(
    expr: &CoreExpr,
    caller: &CoreModule,
    imported: &HashSet<&str>,
    providers: &ProviderIndex,
    calls: &mut HashSet<FunctionKey>,
) {
    match expr {
        CoreExpr::Call { function, args, .. } => {
            if let Some(target) = resolve_call(caller, imported, function, args.len(), providers) {
                calls.insert(target);
            } else {
                // Keep each explicitly selected provider until typed overload
                // resolution chooses the callable. Ambiguity is not dead code.
                for import in &caller.selected_function_imports {
                    if import.local_name == *function {
                        let target = (import.module.clone(), import.function.clone(), args.len());
                        if providers.contains(&target) {
                            calls.insert(target);
                        }
                    }
                }
            }
            collect_many(args, caller, imported, providers, calls);
        }
        CoreExpr::RemoteCall {
            module,
            function,
            args,
            ..
        } => {
            let target = if module == "__receiver__" {
                // Receiver syntax also supports explicitly imported free
                // functions. Keep that scoped edge until normalization;
                // declared receiver candidates alone do not include builders.
                if let Some(provider) =
                    resolve_call(caller, imported, function, args.len(), providers)
                {
                    calls.insert(provider);
                }
                Some((module.clone(), function.clone(), args.len()))
            } else {
                resolve_remote(module, function, args.len(), providers)
            };
            if let Some(target) = target {
                calls.insert(target);
            }
            collect_many(args, caller, imported, providers, calls);
        }
        CoreExpr::RemoteFunRef {
            module,
            function,
            arity,
        } => {
            if let Some(target) = resolve_remote(module, function, *arity, providers) {
                calls.insert(target);
            }
        }
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            collect_many(items, caller, imported, providers, calls)
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        } => {
            collect_calls(head, caller, imported, providers, calls);
            collect_calls(tail, caller, imported, providers, calls);
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            collect_calls(expr, caller, imported, providers, calls);
            for generator in generators {
                collect_pattern_dependencies(
                    &generator.pattern,
                    caller,
                    imported,
                    providers,
                    calls,
                );
                collect_calls(&generator.source, caller, imported, providers, calls);
            }
            collect_many(guards, caller, imported, providers, calls);
        }
        CoreExpr::Let { bindings, body } => {
            for binding in bindings {
                collect_pattern_dependencies(&binding.pattern, caller, imported, providers, calls);
                collect_calls(&binding.value, caller, imported, providers, calls);
            }
            collect_calls(body, caller, imported, providers, calls);
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                collect_calls(&field.value, caller, imported, providers, calls);
            }
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                collect_calls(&field.value, caller, imported, providers, calls);
            }
        }
        CoreExpr::FieldAccess { base, .. } | CoreExpr::RecordAccess { base, .. } => {
            collect_calls(base, caller, imported, providers, calls)
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            collect_calls(base, caller, imported, providers, calls);
            for field in fields {
                collect_calls(&field.value, caller, imported, providers, calls);
            }
        }
        CoreExpr::ConstructorChain {
            base: constructor,
            base_constructor_identity: constructor_identity,
            args,
            record,
            ..
        } => {
            if let Some(target) = resolve_call(
                caller,
                imported,
                &constructor_node(constructor_identity.as_deref().unwrap_or(constructor)),
                0,
                providers,
            ) {
                calls.insert(target);
            }
            collect_many(args, caller, imported, providers, calls);
            collect_calls(record, caller, imported, providers, calls);
        }
        CoreExpr::ConstructorCall {
            type_args: _,
            constructor,
            constructor_identity,
            args,
        } => {
            if let Some(target) = resolve_call(
                caller,
                imported,
                &constructor_node(constructor_identity.as_deref().unwrap_or(constructor)),
                0,
                providers,
            ) {
                calls.insert(target);
            }
            collect_many(args, caller, imported, providers, calls);
        }
        CoreExpr::MutableReceiverCall {
            receiver,
            method,
            args,
            ..
        } => {
            calls.insert(("__receiver__".into(), method.clone(), args.len() + 1));
            collect_calls(receiver, caller, imported, providers, calls);
            collect_many(args, caller, imported, providers, calls);
        }
        CoreExpr::FunctionCall { callee, args } => {
            collect_calls(callee, caller, imported, providers, calls);
            collect_many(args, caller, imported, providers, calls);
        }
        CoreExpr::Cast { expr, .. } => collect_calls(expr, caller, imported, providers, calls),
        CoreExpr::Intrinsic(intrinsic) => {
            if matches!(intrinsic.id, CoreIntrinsicId::VmProcessEntry(_)) {
                if let [CoreExpr::Int(tag)] = intrinsic.args.as_slice() {
                    if *tag > 0 {
                        let function = format!("spawn_{tag}");
                        if let Some(target) =
                            resolve_call(caller, imported, &function, 0, providers)
                        {
                            calls.insert(target);
                        }
                    }
                }
            }
            collect_many(&intrinsic.args, caller, imported, providers, calls);
        }
        CoreExpr::SqlQuery { parameters, .. } => {
            collect_many(parameters, caller, imported, providers, calls)
        }
        CoreExpr::Case { scrutinee, clauses } => {
            collect_calls(scrutinee, caller, imported, providers, calls);
            collect_clauses(clauses, caller, imported, providers, calls);
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            collect_calls(body, caller, imported, providers, calls);
            collect_clauses(of_clauses, caller, imported, providers, calls);
            collect_clauses(catch_clauses, caller, imported, providers, calls);
            if let Some(after) = after_clause {
                collect_calls(&after.trigger, caller, imported, providers, calls);
                collect_calls(&after.body, caller, imported, providers, calls);
            }
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                collect_calls(&clause.condition, caller, imported, providers, calls);
                collect_calls(&clause.body, caller, imported, providers, calls);
            }
        }
        CoreExpr::Lam { params, body, .. } => {
            for pattern in params {
                collect_pattern_dependencies(pattern, caller, imported, providers, calls);
            }
            collect_calls(body, caller, imported, providers, calls)
        }
        CoreExpr::UnaryOp { operand: body, .. } => {
            collect_calls(body, caller, imported, providers, calls)
        }
        CoreExpr::BinaryOp { left, right, .. } => {
            collect_calls(left, caller, imported, providers, calls);
            collect_calls(right, caller, imported, providers, calls);
        }
        CoreExpr::Var(_) => {}
        CoreExpr::Int(_) | CoreExpr::Float(_) | CoreExpr::Binary(_) | CoreExpr::Atom(_) => {}
    }
}

/// Conservatively retains scoped functions named as values before contextual
/// callback specialization has resolved their checked arity and signature.
fn collect_function_value_candidates(
    caller: &CoreModule,
    imported: &HashSet<&str>,
    name: &str,
    providers: &ProviderIndex,
    calls: &mut HashSet<FunctionKey>,
) {
    if let Some((owner, function)) = name.rsplit_once('.') {
        // Checked generic templates carry provider-qualified function values.
        // Keep their source dependency after the template moves to a consumer.
        calls.extend(
            providers
                .value_candidates(function)
                .filter(|(module, _, _)| module == owner)
                .cloned(),
        );
        return;
    }
    calls.extend(
        providers
            .value_candidates(name)
            .filter(|(module, function, _)| {
                module == &caller.module
                    || imported.contains(module.as_str())
                    || imported.contains(format!("{module}.{function}").as_str())
            })
            .cloned(),
    );
}

fn collect_many(
    expressions: &[CoreExpr],
    caller: &CoreModule,
    imported: &HashSet<&str>,
    providers: &ProviderIndex,
    calls: &mut HashSet<FunctionKey>,
) {
    for expression in expressions {
        collect_calls(expression, caller, imported, providers, calls);
    }
}

fn collect_clauses(
    clauses: &[crate::terlan_typeck::CoreCaseClause],
    caller: &CoreModule,
    imported: &HashSet<&str>,
    providers: &ProviderIndex,
    calls: &mut HashSet<FunctionKey>,
) {
    for clause in clauses {
        collect_pattern_dependencies(&clause.pattern, caller, imported, providers, calls);
        if let Some(guard) = &clause.guard {
            collect_calls(guard, caller, imported, providers, calls);
        }
        collect_calls(&clause.body, caller, imported, providers, calls);
    }
}

/// Retains constructor implementations whose physical identity is required by
/// a reachable pattern, even when no reachable expression constructs that
/// variant. Native layout planning needs every variant in a closed union.
fn collect_pattern_dependencies(
    pattern: &CorePattern,
    caller: &CoreModule,
    imported: &HashSet<&str>,
    providers: &ProviderIndex,
    calls: &mut HashSet<FunctionKey>,
) {
    match pattern {
        CorePattern::Constructor {
            name,
            constructor_identity,
            args,
        } => {
            if let Some(target) = resolve_call(
                caller,
                imported,
                &constructor_node(constructor_identity.as_deref().unwrap_or(name)),
                0,
                providers,
            ) {
                calls.insert(target);
            }
            for argument in args {
                collect_pattern_dependencies(argument, caller, imported, providers, calls);
            }
        }
        CorePattern::Tuple(items) | CorePattern::List(items) => {
            for item in items {
                collect_pattern_dependencies(item, caller, imported, providers, calls);
            }
        }
        CorePattern::Alias { pattern, .. } => {
            collect_pattern_dependencies(pattern, caller, imported, providers, calls);
        }
        CorePattern::ListCons { head, tail } => {
            collect_pattern_dependencies(head, caller, imported, providers, calls);
            collect_pattern_dependencies(tail, caller, imported, providers, calls);
        }
        CorePattern::Map(fields) => {
            for field in fields {
                collect_pattern_dependencies(&field.value, caller, imported, providers, calls);
            }
        }
        CorePattern::Record { fields, .. } => {
            for field in fields {
                collect_pattern_dependencies(&field.value, caller, imported, providers, calls);
            }
        }
        CorePattern::Wildcard
        | CorePattern::Var(_)
        | CorePattern::Int(_)
        | CorePattern::Float(_)
        | CorePattern::String(_)
        | CorePattern::StringPattern(_)
        | CorePattern::Atom(_)
        | CorePattern::BinaryLayout { .. } => {}
    }
}
