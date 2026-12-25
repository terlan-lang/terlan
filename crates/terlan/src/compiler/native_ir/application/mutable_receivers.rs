//! Type-directed closure of mutable receiver calls.

use crate::compiler::native_ir::standard_abi;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use super::super::generic_specialization::replace_binding_type;
use crate::terlan_typeck::{
    core_type_from_text, CoreCaseClause, CoreExpr, CoreModule, CorePattern, CoreType,
};

#[path = "mutable_receivers/type_match.rs"]
mod type_match;
pub(in crate::compiler::native_ir::application) use type_match::receiver_types_match;
#[path = "mutable_receivers/type_inference.rs"]
mod type_inference;
use type_inference::{
    constrained_receiver_intrinsic, indexed_receiver_type_arguments, infer_core_type,
    literal_result_receiver_intrinsic, FunctionResults, ResultIndex, Signature,
};
#[path = "mutable_receivers/target_selection.rs"]
mod target_selection;
use target_selection::{
    callable_identity, checked_receiver_call_target, fixed_key_target, projected_key_target,
    receiver_call_target, receiver_storage_type, receiver_target, seed_receiver_callbacks,
};
pub(in crate::compiler::native_ir) use target_selection::{receiver_callable, receiver_signature};
#[cfg(test)]
use target_selection::{receiver_matches, receiver_signature_matches};

#[derive(Clone)]
struct NominalType {
    params: Vec<String>,
    body: CoreType,
    opaque: bool,
}

type NominalTypes = HashMap<String, NominalType>;

#[derive(Clone, PartialEq, Eq)]
pub(in crate::compiler::native_ir) struct ReceiverTarget {
    module: String,
    function: String,
    receiver: CoreType,
    receiver_storage: Option<CoreType>,
    result: Option<CoreType>,
    public: bool,
    generic_params: Vec<String>,
    callback_parameters: Vec<(usize, Vec<CoreType>)>,
    field_type_bounds: Vec<CoreType>,
    field_key_parameters: Vec<(usize, String)>,
    trait_fallback: bool,
    scope_preferred_by: Arc<HashSet<String>>,
    mutable: bool,
    command: bool,
}

/// Resolves mutable receiver syntax to one exact application callable.
///
/// Typechecking has already selected a receiver-method signature, but legacy
/// CoreIR stores only the source method name. Application linking can expose
/// several owners of names such as `put/3`; this pass reconstructs the exact
/// owner from the canonical checked receiver type before native admission.
pub(crate) fn resolve_typed_mutable_receiver_calls(
    cores: &mut [CoreModule],
) -> super::super::NativeIrResult<()> {
    let types = nominal_types(cores);
    let targets = collect_targets(cores, &types);
    // The binding rewrite can also act on already qualified commands.
    // Include registry aliases, which share the same target metadata.
    let mutable = targets
        .iter()
        .filter(|(_, candidates)| candidates.iter().any(|target| target.mutable))
        .map(|((name, arity), _)| (name.as_str(), *arity))
        .collect::<HashSet<_>>();
    // Split immutable signatures from mutable bodies. Later specialization
    // may change either, so the index lives for exactly one resolution pass.
    let mut index = ResultIndex::default();
    index
        .declarations
        .reserve(cores.iter().map(|core| core.functions.len()).sum());
    let mut modules = Vec::with_capacity(cores.len());
    for core in cores {
        let module = core.module.as_str();
        let mut local = HashMap::with_capacity(core.functions.len());
        let mut bodies = Vec::with_capacity(core.functions.len());
        for function in &mut core.functions {
            local.insert(
                (function.name.as_str(), function.arity),
                index.declarations.len(),
            );
            index.declarations.push(Signature {
                module,
                name: &function.name,
                arity: function.arity,
                checked: function.core_return_type.as_ref(),
                spelling: &function.return_type,
                parameters: &function.generic_params,
                concrete: Default::default(),
                parsed: Default::default(),
            });
            bodies.push((
                &function.params,
                function.receiver_command,
                &mut function.clauses,
            ));
        }
        modules.push((module, local, bodies));
    }
    let mut visited = 0;
    let mut resolved = 0;
    for (module, local, bodies) in modules {
        let results = FunctionResults {
            index: &index,
            local,
        };
        for (params, command, clauses) in bodies {
            let variables = std::cell::OnceCell::new();
            for clause in clauses {
                // A command implementation returns the next receiver internally,
                // including when it delegates its final update to another method.
                let body_use = if command {
                    ResultUse::WriteBack
                } else {
                    ResultUse::Value
                };
                for (expression, usage) in clause
                    .guard
                    .iter_mut()
                    .map(|guard| (guard, ResultUse::Value))
                    .chain(std::iter::once((&mut clause.body, body_use)))
                {
                    let Some(expr) = &mut expression.core_expr else {
                        continue;
                    };
                    visited += 1;
                    if !needs_resolution(expr, &results, &mutable) {
                        continue;
                    }
                    resolved += 1;
                    let variables = variables.get_or_init(|| {
                        params
                            .iter()
                            .filter_map(|parameter| {
                                Some((parameter.name.clone(), parameter.core_ty.clone()?))
                            })
                            .collect::<HashMap<_, _>>()
                    });
                    resolve_result(expr, module, variables, &results, &targets, &types, usage)?;
                }
            }
        }
    }
    if crate::compiler_timings::native_enabled() {
        eprintln!(
            "terlc native-aot: receiver-resolution: expressions={visited} revisited={resolved}"
        );
    }
    Ok(())
}

/// Skip lexical type reconstruction only when neither dispatch nor receiver
/// rebinding can change the tree. Rescan after each specialization pass:
/// generated callbacks and newly qualified commands may introduce new work.
fn needs_resolution(
    expr: &CoreExpr,
    functions: &FunctionResults<'_>,
    mutable: &HashSet<(&str, usize)>,
) -> bool {
    super::super::application_calls::any_expression(expr, &mut |item| match item {
        CoreExpr::MutableReceiverCall { .. } => true,
        CoreExpr::RemoteCall {
            module,
            function,
            args,
            ..
        } => module == "__receiver__" || mutable.contains(&(function.as_str(), args.len())),
        CoreExpr::Call { function, args, .. } if !args.is_empty() => {
            match function.rsplit_once('.') {
                Some((owner, method)) => {
                    owner == "__receiver__" || mutable.contains(&(method, args.len()))
                }
                None => {
                    mutable.contains(&(function.as_str(), args.len()))
                        || !functions.contains(function, args.len())
                }
            }
        }
        _ => false,
    })
}

fn nominal_types(cores: &[CoreModule]) -> NominalTypes {
    let mut types = HashMap::new();
    for core in cores {
        for declaration in &core.types {
            let Some(body) = &declaration.core_body else {
                continue;
            };
            let ty = NominalType {
                params: declaration.parameter_names(),
                body: body.clone(),
                opaque: declaration.visibility.is_opaque(),
            };
            for name in [
                declaration.name.clone(),
                format!("{}.{}", core.module, declaration.name),
                crate::terlan_hir::public_type_path(&core.module, &declaration.name),
            ] {
                types.insert(name, ty.clone());
            }
        }
    }
    types
}

/// Checked receiver and trait methods grouped by source method name and arity.
pub(in crate::compiler::native_ir) type ReceiverTargets =
    HashMap<(String, usize), Vec<ReceiverTarget>>;

/// Collects declared methods without interpreting standard-library module names.
pub(in crate::compiler::native_ir) fn receiver_targets(cores: &[CoreModule]) -> ReceiverTargets {
    collect_targets(cores, &nominal_types(cores))
}

#[path = "mutable_receivers/catalog.rs"]
mod catalog;
use catalog::collect_targets;

pub(in crate::compiler::native_ir) fn source_receiver_method_name(internal_name: &str) -> &str {
    let Some((source_name, overload_index)) = internal_name.rsplit_once("__terlan_overload_")
    else {
        return internal_name;
    };
    if overload_index
        .chars()
        .all(|character| character.is_ascii_digit())
    {
        source_name
    } else {
        internal_name
    }
}

// A lexical callback uses the same Core call syntax as a free function until
// specialization. Its first argument is never an implicit receiver.
fn local_callback(locals: &HashMap<String, CoreType>, name: &str, arity: usize) -> bool {
    matches!(locals.get(name), Some(CoreType::Arrow { params, .. }) if params.len() == arity)
}

mod branch;
pub(in crate::compiler::native_ir) use branch::thread_owners;
#[path = "mutable_receivers/command.rs"]
mod command;
use command::{binding_receiver, ResultUse};

fn resolve_expr(
    expr: &mut CoreExpr,
    module: &str,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionResults<'_>,
    targets: &HashMap<(String, usize), Vec<ReceiverTarget>>,
    types: &NominalTypes,
) -> super::super::NativeIrResult<()> {
    resolve_result(
        expr,
        module,
        variables,
        functions,
        targets,
        types,
        ResultUse::Value,
    )
}

fn resolve_result(
    expr: &mut CoreExpr,
    module: &str,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionResults<'_>,
    targets: &HashMap<(String, usize), Vec<ReceiverTarget>>,
    types: &NominalTypes,
    result_use: ResultUse,
) -> super::super::NativeIrResult<()> {
    let tail = |expr: &mut CoreExpr, locals: &HashMap<String, CoreType>| {
        resolve_result(expr, module, locals, functions, targets, types, result_use)
    };
    let resolve_arms = |clauses: &mut [CoreCaseClause],
                        subject: Option<&CoreType>|
     -> super::super::NativeIrResult<()> {
        for clause in clauses {
            let mut locals = variables.clone();
            replace_binding_type(&clause.pattern, subject, &mut locals);
            if let Some(guard) = &mut clause.guard {
                resolve_expr(guard, module, &locals, functions, targets, types)?;
            }
            tail(&mut clause.body, &locals)?;
        }
        Ok(())
    };
    match expr {
        CoreExpr::MutableReceiverCall {
            receiver,
            method,
            target: checked_target,
            type_args,
            args,
            ..
        } => {
            resolve_expr(receiver, module, variables, functions, targets, types)?;
            for argument in args.iter_mut() {
                resolve_expr(argument, module, variables, functions, targets, types)?;
            }
            let Some(mut receiver_type) =
                infer_core_type(receiver, variables, functions, targets, types, module)
            else {
                return Ok(());
            };
            let target = if let Some(identity) = checked_target.as_ref() {
                checked_receiver_call_target(
                    identity,
                    method,
                    args,
                    &mut receiver_type,
                    targets,
                    types,
                )?
            } else {
                receiver_call_target(
                    method,
                    args,
                    type_args,
                    &receiver_type,
                    module,
                    targets,
                    types,
                )
            };
            if let Some((target, fixed_keys)) = target {
                seed_receiver_callbacks(target, &receiver_type, &mut args[fixed_keys..]);
            }
            if target.is_none_or(|(target, _)| target.trait_fallback) {
                if let Some(mut call) =
                    constrained_receiver_intrinsic(method, &receiver_type, args, types, |key| {
                        infer_core_type(key, variables, functions, targets, types, module)
                    })
                {
                    call.args.push(std::mem::replace(
                        receiver.as_mut(),
                        CoreExpr::Atom("Unit".to_string()),
                    ));
                    call.args.append(args);
                    *expr = CoreExpr::Intrinsic(call);
                    return Ok(());
                }
            }
            if let Some((target, fixed_key)) = target {
                if fixed_key == 0 {
                    if let Some(mut call) = literal_result_receiver_intrinsic(
                        target,
                        &receiver_type,
                        args,
                        types,
                        targets,
                        |key| infer_core_type(key, variables, functions, targets, types, module),
                    ) {
                        call.args.push(std::mem::replace(
                            receiver.as_mut(),
                            CoreExpr::Atom("Unit".to_string()),
                        ));
                        call.args.append(args);
                        *expr = CoreExpr::Intrinsic(call);
                        return Ok(());
                    }
                }
                let type_args = indexed_receiver_type_arguments(
                    target,
                    &receiver_type,
                    args,
                    type_args,
                    types,
                    targets,
                    |key| infer_core_type(key, variables, functions, targets, types, module),
                )
                .unwrap_or_default();
                let receiver =
                    std::mem::replace(receiver.as_mut(), CoreExpr::Atom("Unit".to_string()));
                let mut call_args = vec![receiver];
                if fixed_key != 0 {
                    args.drain(..fixed_key);
                }
                call_args.append(args);
                let mut type_args = type_args;
                if target.trait_fallback
                    || receiver_target_is_overloaded(targets, method, call_args.len(), target)
                {
                    type_args.insert(0, receiver_type_evidence(receiver_type));
                }
                *expr = CoreExpr::Call {
                    type_args,
                    function: callable_identity(target, module),
                    args: call_args,
                };
                result_use.project(expr, target.command);
                return Ok(());
            }
            if let Some((intrinsic, return_type)) = super::super::collection_intrinsic_specialization::receiver_intrinsics::typed_receiver_intrinsic(
                &receiver_type,
                method,
                args.len() + 1,
            ) {
                let receiver =
                    std::mem::replace(receiver.as_mut(), CoreExpr::Atom("Unit".to_string()));
                let mut call_args = vec![receiver];
                call_args.append(args);
                let command = intrinsic.requires_receiver_writeback();
                *expr = CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall {
                    effects: crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic_effects(&intrinsic),
                    id: crate::terlan_typeck::CoreIntrinsicId::Primitive(intrinsic),
                    args: call_args,
                    return_type,
                    span: crate::terlan_syntax::span::Span::new(0, 0),
                });
                result_use.project(expr, command);
                return Ok(());
            }
        }
        CoreExpr::RemoteCall {
            type_args,
            module: receiver_module,
            function,
            args,
        } if receiver_module == "__receiver__" => {
            let Some((receiver, arguments)) = args.split_first_mut() else {
                return Ok(());
            };
            resolve_expr(receiver, module, variables, functions, targets, types)?;
            let receiver_type =
                infer_core_type(receiver, variables, functions, targets, types, module);
            let target = receiver_type.as_ref().and_then(|receiver_type| {
                receiver_call_target(
                    function,
                    arguments,
                    type_args,
                    receiver_type,
                    module,
                    targets,
                    types,
                )
            });
            // Resolve receiver-dependent lambda types before dispatching calls
            // inside their bodies. Core retains explicit annotations as well.
            if let (Some((target, fixed_keys)), Some(receiver_type)) = (target, &receiver_type) {
                seed_receiver_callbacks(target, receiver_type, &mut arguments[fixed_keys..]);
            }
            for argument in arguments {
                resolve_expr(argument, module, variables, functions, targets, types)?;
            }
            if type_args.is_empty() && target.is_none_or(|(target, _)| target.trait_fallback) {
                if let Some(mut call) = receiver_type.as_ref().and_then(|receiver| {
                    constrained_receiver_intrinsic(function, receiver, &args[1..], types, |key| {
                        infer_core_type(key, variables, functions, targets, types, module)
                    })
                }) {
                    call.args = std::mem::take(args);
                    *expr = CoreExpr::Intrinsic(call);
                    return Ok(());
                }
            }
            if let Some((target, fixed_key)) = target {
                if type_args.is_empty() && fixed_key == 0 {
                    if let Some(mut call) = receiver_type.as_ref().and_then(|receiver| {
                        literal_result_receiver_intrinsic(
                            target,
                            receiver,
                            &args[1..],
                            types,
                            targets,
                            |key| {
                                infer_core_type(key, variables, functions, targets, types, module)
                            },
                        )
                    }) {
                        call.args = std::mem::take(args);
                        *expr = CoreExpr::Intrinsic(call);
                        return Ok(());
                    }
                }
                if fixed_key == 0 {
                    if let Some(inferred) = receiver_type.as_ref().and_then(|receiver| {
                        indexed_receiver_type_arguments(
                            target,
                            receiver,
                            &args[1..],
                            type_args,
                            types,
                            targets,
                            |key| {
                                infer_core_type(key, variables, functions, targets, types, module)
                            },
                        )
                    }) {
                        *type_args = inferred;
                    }
                }
                if fixed_key != 0 {
                    args.drain(1..=fixed_key);
                }
                *expr = CoreExpr::Call {
                    type_args: {
                        if target.trait_fallback
                            || receiver_target_is_overloaded(targets, function, args.len(), target)
                        {
                            type_args.insert(
                                0,
                                receiver_type_evidence(
                                    receiver_type.expect(
                                        "resolved receiver target retains its checked type",
                                    ),
                                ),
                            );
                        }
                        std::mem::take(type_args)
                    },
                    function: callable_identity(target, module),
                    args: std::mem::take(args),
                };
                result_use.project(expr, target.command);
                return Ok(());
            }
            if let Some((intrinsic, return_type)) = receiver_type.as_ref().and_then(|receiver| {
                super::super::collection_intrinsic_specialization::receiver_intrinsics::typed_receiver_intrinsic(
                    receiver,
                    function,
                    args.len(),
                )
            }) {
                let command = intrinsic.requires_receiver_writeback();
                *expr = CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall {
                    effects: crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic_effects(&intrinsic),
                    id: crate::terlan_typeck::CoreIntrinsicId::Primitive(intrinsic),
                    args: std::mem::take(args),
                    return_type,
                    span: crate::terlan_syntax::span::Span::new(0, 0),
                });
                result_use.project(expr, command);
                return Ok(());
            }
        }
        CoreExpr::Let { bindings, body } => {
            let mut locals = variables.clone();
            let mut rewritten = Vec::with_capacity(bindings.len());
            for mut binding in std::mem::take(bindings) {
                thread_owners(&mut binding, &locals, |value| {
                    command::receiver(value, false, &locals, module, targets, types)
                        .map(|(name, _)| name)
                });
                let receiver = binding_receiver(&binding, &locals, module, targets, types);
                let usage = ResultUse::binding(&binding, &locals, receiver.is_some());
                resolve_result(
                    &mut binding.value,
                    module,
                    &locals,
                    functions,
                    targets,
                    types,
                    usage,
                )?;
                if let Some((name, command)) = receiver {
                    let receiver_continuation = matches!(
                        &binding.pattern,
                        CorePattern::Var(binding_name) if binding_name == &name
                    );
                    // The internal receiver result is not another public command
                    // invocation when this pass runs again after source linking.
                    let value = CoreExpr::Cast {
                        expr: Box::new(std::mem::replace(
                            &mut binding.value,
                            CoreExpr::Atom("Unit".into()),
                        )),
                        target_type: locals.get(&name).expect("checked receiver type").clone(),
                    };
                    rewritten.push(crate::terlan_typeck::CoreLetBinding {
                        pattern: CorePattern::Var(name),
                        value,
                    });
                    if !command || receiver_continuation {
                        continue;
                    }
                }
                let binding_type =
                    infer_core_type(&binding.value, &locals, functions, targets, types, module);
                replace_binding_type(&binding.pattern, binding_type.as_ref(), &mut locals);
                rewritten.push(binding);
            }
            *bindings = rewritten;
            tail(body, &locals)?;
        }
        CoreExpr::Call {
            function,
            type_args,
            args,
        } => {
            for argument in args.iter_mut() {
                resolve_expr(argument, module, variables, functions, targets, types)?;
            }
            // A qualified call or a known local function is already resolved.
            // Inferring its first argument can traverse an entire producer tree.
            if function.contains('.')
                || local_callback(variables, function, args.len())
                || functions.contains(function, args.len())
            {
                result_use.project_qualified(expr, targets);
                return Ok(());
            }
            let Some(receiver_type) = args.first().and_then(|receiver| {
                infer_core_type(receiver, variables, functions, targets, types, module)
            }) else {
                return Ok(());
            };
            let target = receiver_call_target(
                function,
                &args[1..],
                type_args,
                &receiver_type,
                module,
                targets,
                types,
            );
            if let Some((target, _)) = target {
                *function = callable_identity(target, module);
            }
        }
        CoreExpr::RemoteCall { args, .. }
        | CoreExpr::ConstructorCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => {
            for argument in args.iter_mut() {
                resolve_expr(argument, module, variables, functions, targets, types)?;
            }
            result_use.project_qualified(expr, targets);
        }
        CoreExpr::FunctionCall { callee, args } => {
            resolve_expr(callee, module, variables, functions, targets, types)?;
            for argument in args {
                resolve_expr(argument, module, variables, functions, targets, types)?;
            }
        }
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            for item in items {
                resolve_expr(item, module, variables, functions, targets, types)?;
            }
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::BinaryOp {
            left: head,
            right: tail,
            ..
        } => {
            resolve_expr(head, module, variables, functions, targets, types)?;
            resolve_expr(tail, module, variables, functions, targets, types)?;
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                resolve_expr(
                    &mut field.value,
                    module,
                    variables,
                    functions,
                    targets,
                    types,
                )?;
            }
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                resolve_expr(
                    &mut field.value,
                    module,
                    variables,
                    functions,
                    targets,
                    types,
                )?;
            }
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            resolve_expr(base, module, variables, functions, targets, types)?;
            for field in fields {
                resolve_expr(
                    &mut field.value,
                    module,
                    variables,
                    functions,
                    targets,
                    types,
                )?;
            }
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::UnaryOp { operand: base, .. } => {
            resolve_expr(base, module, variables, functions, targets, types)?;
        }
        CoreExpr::Cast { expr: base, .. } => tail(base, variables)?,
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => {
            let locals = super::super::generic_specialization::lambda_type_scope(
                params,
                parameter_types,
                variables,
            );
            resolve_expr(body, module, &locals, functions, targets, types)?;
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                resolve_expr(
                    &mut clause.condition,
                    module,
                    variables,
                    functions,
                    targets,
                    types,
                )?;
                tail(&mut clause.body, variables)?;
            }
        }
        CoreExpr::Case { scrutinee, clauses } => {
            resolve_expr(scrutinee, module, variables, functions, targets, types)?;
            let ty = infer_core_type(scrutinee, variables, functions, targets, types, module)
                .map(|ty| case_pattern_type(&ty, types));
            resolve_arms(clauses, ty.as_ref())?;
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            let protected = if of_clauses.is_empty() {
                tail(body, variables)?;
                None
            } else {
                resolve_expr(body, module, variables, functions, targets, types)?;
                infer_core_type(body, variables, functions, targets, types, module)
                    .map(|ty| case_pattern_type(&ty, types))
            };
            for (clauses, subject) in
                CoreType::try_subjects(of_clauses, catch_clauses, protected.as_ref())
            {
                resolve_arms(clauses, subject)?;
            }
            if let Some(after) = after_clause {
                resolve_expr(
                    &mut after.trigger,
                    module,
                    variables,
                    functions,
                    targets,
                    types,
                )?;
                tail(&mut after.body, variables)?;
            }
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            for argument in args {
                resolve_expr(argument, module, variables, functions, targets, types)?;
            }
            resolve_expr(record, module, variables, functions, targets, types)?;
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            let mut locals = variables.clone();
            for generator in generators {
                resolve_expr(
                    &mut generator.source,
                    module,
                    &locals,
                    functions,
                    targets,
                    types,
                )?;
                let source = infer_core_type(
                    &generator.source,
                    &locals,
                    functions,
                    targets,
                    types,
                    module,
                );
                super::super::collection_intrinsic_specialization::bind_generator(
                    &generator.pattern,
                    source.as_ref(),
                    &mut locals,
                );
            }
            for guard in guards {
                resolve_expr(guard, module, &locals, functions, targets, types)?;
            }
            resolve_expr(expr, module, &locals, functions, targets, types)?;
        }
        CoreExpr::SqlQuery { parameters, .. } => {
            for parameter in parameters {
                resolve_expr(parameter, module, variables, functions, targets, types)?;
            }
        }
        CoreExpr::Index { base, index } => {
            resolve_expr(base, module, variables, functions, targets, types)?;
            resolve_expr(index, module, variables, functions, targets, types)?;
        }
        CoreExpr::Atom(_)
        | CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
    Ok(())
}

fn receiver_target_is_overloaded(
    targets: &ReceiverTargets,
    method: &str,
    arity: usize,
    selected: &ReceiverTarget,
) -> bool {
    targets
        .get(&(method.to_string(), arity))
        .is_some_and(|candidates| {
            candidates
                .iter()
                .filter(|candidate| {
                    candidate.module == selected.module && candidate.function == selected.function
                })
                .count()
                > 1
        })
}

fn receiver_type_evidence(receiver: CoreType) -> CoreType {
    CoreType::Apply {
        constructor: super::overloads::RECEIVER_TYPE_EVIDENCE.to_string(),
        args: vec![receiver],
    }
}

/// Expands atom aliases used as constructor discriminants without erasing
/// nominal payload identities needed by receiver dispatch.
fn case_pattern_type(scrutinee_type: &CoreType, types: &NominalTypes) -> CoreType {
    // Option and Result preserve their applied payload types so
    // constructor binding can recover the exact generic value.
    // Other nominal unions need their provider-owned storage
    // shape here to expose aliased atom discriminants.
    let pattern_type = if matches!(
        scrutinee_type,
        CoreType::Apply { constructor, args }
            if standard_abi::tagged_application(constructor, args.len())
    ) {
        scrutinee_type.clone()
    } else {
        receiver_storage_type(scrutinee_type, types).unwrap_or_else(|| scrutinee_type.clone())
    };
    expand_pattern_tag_aliases(&pattern_type, types)
}

fn expand_pattern_tag_aliases(ty: &CoreType, types: &NominalTypes) -> CoreType {
    fn expand(
        ty: &CoreType,
        types: &NominalTypes,
        active: &mut std::collections::HashSet<String>,
    ) -> CoreType {
        use crate::terlan_typeck::CoreTupleTypeElem;

        match ty {
            CoreType::Named(name) => {
                let Some(alias) = types.get(name) else {
                    return ty.clone();
                };
                if !matches!(alias.body, CoreType::AtomLiteral(_) | CoreType::Named(_))
                    || !active.insert(name.clone())
                {
                    return ty.clone();
                }
                let expanded = expand(&alias.body, types, active);
                active.remove(name);
                expanded
            }
            CoreType::Union(variants) => CoreType::Union(
                variants
                    .iter()
                    .map(|variant| expand(variant, types, active))
                    .collect(),
            ),
            CoreType::Tuple(elements) => CoreType::Tuple(
                elements
                    .iter()
                    .map(|element| match element {
                        CoreTupleTypeElem::Type(ty) => {
                            CoreTupleTypeElem::Type(expand(ty, types, active))
                        }
                        CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                            name: name.clone(),
                            ty: expand(ty, types, active),
                        },
                    })
                    .collect(),
            ),
            _ => ty.clone(),
        }
    }

    expand(ty, types, &mut std::collections::HashSet::new())
}

#[cfg(test)]
#[path = "mutable_receivers_test.rs"]
mod tests;
