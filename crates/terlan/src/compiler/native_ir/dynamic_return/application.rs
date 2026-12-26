//! Close abstract return types using already resolved callable results.

use super::super::generic_specialization::CallableTemplates;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::terlan_typeck::{CoreExpr, CoreFunction, CoreModule, CoreType};

type Results = super::super::NativeFunctionCoreTypes;
type Key = super::super::LocalFunctionIdentity;

fn open_result(ty: &CoreType) -> bool {
    ty.is_dynamic_type() || matches!(ty, CoreType::Number | CoreType::Term)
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
    let mut pending = false;
    for core in &mut *cores {
        for function in &mut core.functions {
            if function.source.is_none()
                || function.native_operation.is_some()
                || function.clauses.is_empty()
            {
                continue;
            }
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
            retain_return_bindings(function, Some(&domains), declarations, &core.module);
            pending |= function.generic_params.is_empty()
                && function
                    .core_return_type
                    .as_ref()
                    .is_some_and(forwarded_result)
                && !constructs_result(function);
        }
    }
    // Before contextualizing literals at call sites, settle stored producer
    // chains. Inlining can otherwise remove the sole witness for a wrapper.
    if pending {
        resolve_returns(cores, ReturnPass::Forwarded);
    }
}

/// Only the body can establish which input supplies each position. Fresh
/// values must restore the exact declared domains. A stored aggregate can
/// retain a more specific witness for each explicitly open field.
fn retain_return_bindings(
    function: &mut CoreFunction,
    domains: Option<&HashMap<String, CoreType>>,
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
    let stored = !constructs_value(body);
    if !stored && domains.is_none_or(HashMap::is_empty) {
        return;
    }
    let locals = function
        .params
        .iter()
        .filter_map(|p| Some((p.name.clone(), p.core_ty.clone()?)))
        .collect();
    // The declaration pass retains fields from local binders. A generic
    // forwarding call needs the callable catalog to substitute the caller's
    // binders, which need not have the same indices as the producer's.
    let inferred = match domains {
        Some(_) => super::infer_with_fields(body, &locals, Some((declarations, module))),
        None => {
            super::super::generic_specialization::infer_type(body, &locals, declarations, module)
        }
    };
    let Some(inferred) = inferred else { return };
    if inferred != *declared
        && ((stored && forwarded_layout(declared, &inferred))
            || domains.is_some_and(|domains| {
                !domains.is_empty() && restore_domains(&inferred, domains) == *declared
            }))
    {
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

/// A qualified name and arity is usable only when every declaration has
/// resolved to the same return type. A conflict cannot be repaired by a
/// later declaration that happens to agree with one of the candidates.
#[derive(Default)]
struct ReturnGroup {
    witness: Option<Arc<CoreType>>,
    missing: usize,
    conflict: bool,
}

impl ReturnGroup {
    fn observe(&mut self, ty: CoreType) {
        if let Some(prior) = &self.witness {
            self.conflict |= **prior != ty;
        } else {
            self.witness = Some(Arc::new(ty));
        }
    }
}

fn return_index(
    cores: &[CoreModule],
    mut result_of: impl FnMut((usize, usize), &CoreFunction) -> Option<CoreType>,
) -> (Results, HashMap<Key, ReturnGroup>) {
    let mut groups = HashMap::<_, ReturnGroup>::new();
    for (module, core) in cores.iter().enumerate() {
        for (index, function) in core.functions.iter().enumerate() {
            let key = (format!("{}.{}", core.module, function.name), function.arity);
            let group = groups.entry(key).or_default();
            match result_of((module, index), function) {
                Some(ty) => group.observe(ty),
                None => group.missing += 1,
            }
        }
    }
    let mut results = Results::new();
    let mut waiting = HashMap::new();
    for (key, group) in groups {
        if group.missing != 0 {
            waiting.insert(key, group);
        } else if !group.conflict {
            if let Some(result) = group.witness {
                results.insert(key, result);
            }
        }
    }
    (results, waiting)
}

pub(in crate::compiler::native_ir) fn callable_results(
    cores: &[CoreModule],
    result_of: impl Fn(&CoreFunction) -> Option<CoreType>,
) -> Results {
    return_index(cores, |_, function| result_of(function)).0
}

/// A module sees all qualified results plus its own short names. Keep
/// temporary aliases and outlined helpers scoped to this visit. No caller
/// may mutate the shared table without recording the previous binding.
pub(in crate::compiler::native_ir) struct VisibleResults<'a> {
    results: &'a mut Results,
    prior: Vec<(Key, Option<Arc<CoreType>>)>,
}

impl<'a> VisibleResults<'a> {
    pub(in crate::compiler::native_ir) fn new(core: &CoreModule, results: &'a mut Results) -> Self {
        // Resolve every qualified key against the original table before
        // installing aliases: a local name may itself contain dots.
        let mut prior = Vec::new();
        for function in &core.functions {
            let key = (format!("{}.{}", core.module, function.name), function.arity);
            if let Some(result) = results.get(&key) {
                prior.push((
                    (function.name.clone(), function.arity),
                    Some(result.clone()),
                ));
            }
        }
        for (key, result) in &mut prior {
            if let Some(value) = result.take() {
                *result = results.insert(key.clone(), value);
            }
        }
        Self { results, prior }
    }

    pub(in crate::compiler::native_ir) fn insert(&mut self, key: Key, result: Arc<CoreType>) {
        let previous = self.results.insert(key.clone(), result);
        self.prior.push((key, previous));
    }
}

impl std::ops::Deref for VisibleResults<'_> {
    type Target = Results;
    fn deref(&self) -> &Results {
        self.results
    }
}

impl Drop for VisibleResults<'_> {
    fn drop(&mut self) {
        for (key, previous) in self.prior.drain(..).rev() {
            if let Some(value) = previous {
                self.results.insert(key, value);
            } else {
                self.results.remove(&key);
            }
        }
    }
}

/// A named callback can forward an already boxed result through several
/// modules. Specialization needs that storage evidence before cloning a
/// consumer. Only accept the exact witness for the declared open domain.
pub(in crate::compiler::native_ir) fn propagate_scalar_returns(
    cores: &mut [CoreModule],
    templates: &CallableTemplates,
) {
    resolve_returns(cores, ReturnPass::Scalar(templates));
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
/// Returns the number of call-aware body visits for profiling.
pub(in crate::compiler::native_ir) fn close_application_returns(cores: &mut [CoreModule]) -> usize {
    resolve_returns(cores, ReturnPass::Final)
}

/// Reuse the same checked producer chain as explicit generic calls. An
/// ordinary wrapper has no caller proof for its parameters, so only start
/// with a call that supplies its own empty arguments.
fn close_forwarded_empty(function: &mut CoreFunction, module: &str, templates: &CallableTemplates) {
    let Some(CoreType::List(item)) = &function.core_return_type else {
        return;
    };
    let Some(storage) = super::scalar_storage(item) else {
        return;
    };
    let [clause] = function.clauses.as_slice() else {
        return;
    };
    if function.source.is_none()
        || function.native_operation.is_some()
        || !matches!(
            clause
                .body
                .core_expr
                .as_ref()
                .map(super::super::empty_list_values::without_list_casts),
            Some(CoreExpr::Call { .. })
        )
        || !templates.returns_empty_list(function, module)
    {
        return;
    }
    let result = CoreType::List(Box::new(storage));
    function.return_type = result.contract_text();
    function.core_return_type = Some(result);
}

/// Match the visibility of a module's short names without installing all
/// aliases on every pass. Record only results actually requested, including
/// misses behind let bindings, control flow and qualified calls.
struct ReturnLookup<'a> {
    module: &'a str,
    locals: &'a HashSet<Key>,
    results: &'a Results,
    missing: Vec<Key>,
}

impl ReturnLookup<'_> {
    fn get(&mut self, key: Key) -> Option<CoreType> {
        if self.locals.contains(&key) {
            let local = (format!("{}.{}", self.module, key.0), key.1);
            if let Some(result) = self.results.get(&local) {
                return Some(result.as_ref().clone());
            }
            self.missing.push(local);
        }
        if let Some(result) = self.results.get(&key) {
            return Some(result.as_ref().clone());
        }
        self.missing.push(key);
        None
    }
}

/// A stored value has already chosen a representation. Only a fresh
/// producer can build its fields directly in the declared open slots.
pub(super) fn constructs_result(function: &CoreFunction) -> bool {
    !function.clauses.is_empty()
        && function
            .clauses
            .iter()
            .all(|clause| clause.body.core_expr.as_ref().is_some_and(constructs_value))
}

fn constructs_value(body: &CoreExpr) -> bool {
    match body {
        // A nullary variant is a fresh atom. It has no stored payload
        // whose layout could constrain the other branches of this sum.
        CoreExpr::Atom(_) => true,
        CoreExpr::Cast { expr, .. } => constructs_value(expr),
        CoreExpr::Let { bindings, body } => {
            let producer =
                super::super::expression::free_variable_analysis::result_binding(bindings, body)
                    .map_or(body.as_ref(), |index| &bindings[index].value);
            constructs_value(producer)
        }
        CoreExpr::If { clauses } => clauses.iter().all(|arm| constructs_value(&arm.body)),
        CoreExpr::Case { clauses, .. } => clauses.iter().all(|arm| constructs_value(&arm.body)),
        _ => super::super::expression::needs_contextual_type(body),
    }
}

/// A checked forwarding call may narrow open fields, but must reproduce
/// every fixed part of the declared layout, including labels and order.
fn forwarded_layout(declared: &CoreType, witness: &CoreType) -> bool {
    use crate::terlan_typeck::CoreTupleTypeElem::{Field, Type};
    match (declared, witness) {
        (CoreType::Dynamic | CoreType::Term, ty) => {
            !matches!(ty, CoreType::Never)
                && !ty.any_type(|t| {
                    matches!(t, CoreType::Term | CoreType::Dynamic | CoreType::Deferred)
                })
        }
        (CoreType::List(a), CoreType::List(b)) => forwarded_layout(a, b),
        (CoreType::Map(a), CoreType::Map(b)) => {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    a.key == b.key
                        && a.operator == b.operator
                        && a.readonly == b.readonly
                        && forwarded_layout(&a.value, &b.value)
                })
        }
        (CoreType::Tuple(a), CoreType::Tuple(b)) => {
            a.len() == b.len()
                && a.iter().zip(b).all(|pair| match pair {
                    (Type(a), Type(b)) => forwarded_layout(a, b),
                    (Field { name: left, ty: a }, Field { name: right, ty: b }) => {
                        left == right && forwarded_layout(a, b)
                    }
                    _ => false,
                })
        }
        _ => declared == witness,
    }
}

fn forwarded_result(ty: &CoreType) -> bool {
    matches!(
        ty,
        CoreType::List(_) | CoreType::Map(_) | CoreType::Tuple(_)
    ) && ty.any_type(|t| matches!(t, CoreType::Term | CoreType::Dynamic))
}

#[derive(Clone, Copy)]
enum ReturnPass<'a> {
    Forwarded,
    Scalar(&'a CallableTemplates),
    Final,
}

fn resolve_returns(cores: &mut [CoreModule], pass: ReturnPass<'_>) -> usize {
    // Number already has a closed tagged ABI. Only reconsider unresolved
    // single-clause bodies. Local inference does not consult other functions,
    // so its answer cannot change when a callee is resolved.
    let unresolved = |ty: &CoreType| match pass {
        ReturnPass::Forwarded => forwarded_result(ty),
        ReturnPass::Scalar(_) => open_result(ty) && *ty != CoreType::Number,
        ReturnPass::Final => (open_result(ty) && *ty != CoreType::Number) || forwarded_result(ty),
    };
    let mut tasks = Vec::new();
    let mut locals = Vec::with_capacity(cores.len());
    let mut inferred = HashMap::new();
    for (module, core) in cores.iter_mut().enumerate() {
        let start = tasks.len();
        for (index, function) in core.functions.iter_mut().enumerate() {
            if let ReturnPass::Scalar(templates) = pass {
                if !function.generic_params.is_empty() {
                    if function
                        .core_return_type
                        .as_ref()
                        .is_some_and(forwarded_result)
                        && function
                            .generic_params
                            .iter()
                            .any(|name| name.starts_with(INPUT_PREFIX))
                    {
                        retain_return_bindings(function, None, templates, &core.module);
                    }
                    continue;
                }
                close_forwarded_empty(function, &core.module, templates);
                if function.source.is_some()
                    && function.native_operation.is_none()
                    && function
                        .core_return_type
                        .as_ref()
                        .is_some_and(forwarded_result)
                    && constructs_result(function)
                {
                    super::close_aggregate_return(function);
                }
            }
            if !function.core_return_type.as_ref().is_some_and(unresolved) {
                continue;
            }
            if matches!(pass, ReturnPass::Forwarded)
                && (!function.generic_params.is_empty()
                    || function.source.is_none()
                    || function.native_operation.is_some()
                    || constructs_result(function))
            {
                continue;
            }
            if let Some(result) = super::inferred_dynamic_return_type(function) {
                if matches!(pass, ReturnPass::Final) {
                    inferred.insert((module, index), result);
                }
                continue;
            }
            let [clause] = function.clauses.as_slice() else {
                continue;
            };
            if clause.body.core_expr.is_some() {
                let variables = function
                    .params
                    .iter()
                    .filter_map(|p| Some((p.name.clone(), p.core_ty.clone()?)))
                    .collect();
                tasks.push(Some((module, index, variables)));
            }
        }
        locals.push(if start == tasks.len() {
            HashSet::new()
        } else {
            core.functions
                .iter()
                .map(|f| (f.name.clone(), f.arity))
                .collect()
        });
    }
    if tasks.is_empty() {
        return 0;
    }
    let (mut results, mut waiting) = return_index(cores, |id, function| {
        let declared = function.core_return_type.as_ref();
        if matches!(pass, ReturnPass::Forwarded) {
            declared
                .filter(|ty| {
                    super::carries_values(ty)
                        && !unresolved(ty)
                        && function.generic_params.is_empty()
                })
                .cloned()
        } else if matches!(pass, ReturnPass::Scalar(_)) {
            declared.filter(|ty| super::is_scalar_storage(ty)).cloned()
        } else {
            inferred
                .remove(&id)
                .or_else(|| declared.cloned())
                .filter(|ty| !unresolved(ty))
        }
    });
    // Publish only after finishing a round, so a later declaration cannot
    // observe a different set of results just because of its position.
    let mut blocked = HashMap::<Key, HashSet<usize>>::new();
    let mut active: Vec<_> = (0..tasks.len()).collect();
    let mut visits = 0;
    let mut ready = Vec::new();
    while !active.is_empty() {
        for id in active.drain(..) {
            let Some((module, index, variables)) = tasks[id].as_ref() else {
                continue;
            };
            let core = &mut cores[*module];
            let function = &mut core.functions[*index];
            let Some(body) = function.clauses[0].body.core_expr.as_ref() else {
                continue;
            };
            let mut lookup = ReturnLookup {
                module: &core.module,
                locals: &locals[*module],
                results: &results,
                missing: Vec::new(),
            };
            visits += 1;
            let result = super::super::structured_case::core_expr_type_with_lookup(
                body,
                variables,
                &mut |key| lookup.get(key),
            )
            .filter(|ty| !unresolved(ty));
            let Some(result) = result.filter(|ty| {
                if !matches!(pass, ReturnPass::Scalar(_)) {
                    return function.core_return_type.as_ref().is_some_and(|declared| {
                        open_result(declared) || forwarded_layout(declared, ty)
                    });
                }
                function
                    .core_return_type
                    .as_ref()
                    .and_then(super::scalar_storage)
                    .as_ref()
                    == Some(ty)
            }) else {
                for key in lookup.missing {
                    if waiting.contains_key(&key) {
                        blocked.entry(key).or_default().insert(id);
                    }
                }
                continue;
            };
            let key = (format!("{}.{}", core.module, function.name), function.arity);
            if let Some(group) = waiting.get_mut(&key) {
                group.missing -= 1;
                group.observe(result.clone());
                if group.missing == 0 && !group.conflict {
                    if let Some(ty) = group.witness.take() {
                        ready.push((key, ty));
                    }
                }
            }
            function.return_type = result.contract_text();
            function.core_return_type = Some(result);
            tasks[id] = None;
        }
        for (key, ty) in ready.drain(..) {
            if let Some(callers) = blocked.remove(&key) {
                active.extend(callers);
            }
            results.insert(key, ty);
        }
        active.sort_unstable();
        active.dedup();
    }
    if crate::compiler_timings::native_enabled() {
        let phase = match pass {
            ReturnPass::Forwarded => "forwarded",
            ReturnPass::Scalar(_) => "early",
            ReturnPass::Final => "final",
        };
        eprintln!(
            "terlc native-aot: return-resolution: phase={phase} candidates={} visits={visits}",
            tasks.len()
        );
    }
    visits
}
