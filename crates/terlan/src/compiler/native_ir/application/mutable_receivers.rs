//! Type-directed closure of mutable receiver calls.

use std::collections::HashMap;

use crate::terlan_typeck::{core_type_from_text, CoreExpr, CoreModule, CorePattern, CoreType};

#[path = "mutable_receivers/type_match.rs"]
mod type_match;
pub(in crate::compiler::native_ir::application) use type_match::receiver_types_match;
#[path = "mutable_receivers/type_inference.rs"]
mod type_inference;
use type_inference::{
    constrained_receiver_intrinsic, indexed_receiver_refines_literal,
    indexed_receiver_type_arguments, infer_core_type, literal_result_receiver_intrinsic,
};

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
    scope_preferred: bool,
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
    let targets = receiver_targets(cores);
    let types = nominal_types(cores);
    let qualified_results = function_results(cores);
    for core in cores {
        let type_modules = core
            .imports
            .iter()
            .filter(|import| import.kind == crate::terlan_typeck::CoreImportKind::TypeModule)
            .map(|import| import.module.as_str())
            .collect::<std::collections::HashSet<_>>();
        let mut scoped_targets = targets.clone();
        for candidates in scoped_targets.values_mut() {
            for target in candidates {
                target.scope_preferred =
                    target.module == core.module || type_modules.contains(target.module.as_str());
            }
        }
        let mut results = qualified_results.clone();
        for function in &core.functions {
            if let Some(result) = function
                .core_return_type
                .clone()
                .or_else(|| core_type_from_text(&function.return_type))
            {
                results.insert((function.name.clone(), function.arity), result);
            }
        }
        let module = core.module.clone();
        for function in &mut core.functions {
            let variables = function
                .params
                .iter()
                .filter_map(|parameter| {
                    parameter
                        .core_ty
                        .clone()
                        .map(|ty| (parameter.name.clone(), ty))
                })
                .collect::<HashMap<_, _>>();
            for clause in &mut function.clauses {
                if let Some(guard) = clause
                    .guard
                    .as_mut()
                    .and_then(|summary| summary.core_expr.as_mut())
                {
                    resolve_expr(
                        guard,
                        &module,
                        &variables,
                        &results,
                        &scoped_targets,
                        &types,
                    )?;
                }
                if let Some(body) = clause.body.core_expr.as_mut() {
                    resolve_expr(body, &module, &variables, &results, &scoped_targets, &types)?;
                }
            }
        }
    }
    Ok(())
}

fn nominal_types(cores: &[CoreModule]) -> NominalTypes {
    let mut types = HashMap::new();
    for core in cores {
        for declaration in &core.types {
            let Some(body) = &declaration.core_body else {
                continue;
            };
            let ty = NominalType {
                params: declaration.params.clone(),
                body: body.clone(),
                opaque: declaration.visibility == crate::terlan_typeck::CoreVisibility::Opaque,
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
    let mut targets = HashMap::<(String, usize), Vec<ReceiverTarget>>::new();
    let types = nominal_types(cores);
    let nominal_parameters = super::super::generic_specialization::nominal_parameter_catalog(cores);
    let registry = crate::support::js_binding_registry::registry().ok();
    for core in cores {
        for function in &core.functions {
            let method = if function.receiver_method {
                &function.name
            } else if let Some(identity) = &function.trait_method {
                &identity.method
            } else {
                continue;
            };
            let Some(receiver) = function.params.first().and_then(|parameter| {
                parameter
                    .core_ty
                    .clone()
                    .or_else(|| core_type_from_text(&parameter.ty))
            }) else {
                continue;
            };
            let receiver_storage = receiver_storage_type(&receiver, &types);
            let target = ReceiverTarget {
                module: core.module.clone(),
                function: function.name.clone(),
                receiver,
                receiver_storage,
                result: function
                    .core_return_type
                    .clone()
                    .or_else(|| core_type_from_text(&function.return_type)),
                public: function.public,
                trait_fallback: !function.receiver_method,
                scope_preferred: false,
                mutable: function.receiver_mutable,
                command: function.receiver_command,
                generic_params:
                    super::super::generic_specialization::generic_parameters_with_nominals(
                        function,
                        &nominal_parameters,
                    ),
                callback_parameters: function
                    .params
                    .iter()
                    .skip(1)
                    .enumerate()
                    .filter_map(|(index, parameter)| {
                        let ty = parameter.core_ty.clone()
                            .or_else(|| core_type_from_text(&parameter.ty))?;
                        let CoreType::Arrow { params, .. } = ty else {
                            return None;
                        };
                        Some((index, params))
                    })
                    .collect(),
                field_type_bounds: function
                    .generic_bounds
                    .iter()
                    .filter(|bound| matches!(bound, CoreType::Apply { constructor, .. }
                        if crate::support::js_binding_registry::RecordFieldBound::from_canonical_name(constructor).is_some()))
                    .cloned()
                    .collect(),
                field_key_parameters: function.params.iter().enumerate().filter_map(|(index, parameter)| {
                    let ty = parameter.core_ty.as_ref()?;
                    let CoreType::Named(name) = ty else {
                        return None;
                    };
                    super::super::generic_specialization::record_key_parameter(function, ty)
                        .then(|| (index, name.clone()))
                }).collect(),
            };
            let alias = registry
                .filter(|_| function.receiver_method)
                .and_then(|registry| {
                    registry.receiver_method_alias(&core.module, method, function.arity)
                });
            for name in std::iter::once(method.as_str()).chain(alias) {
                let candidates = targets
                    .entry((name.to_owned(), function.arity))
                    .or_default();
                if !candidates.contains(&target) {
                    candidates.push(target.clone());
                }
            }
        }
    }
    targets
}

fn binding_receiver(
    binding: &crate::terlan_typeck::CoreLetBinding,
    locals: &HashMap<String, CoreType>,
    module: &str,
    targets: &ReceiverTargets,
) -> Option<(String, bool)> {
    // Sequence temporaries cannot collide with source identifiers.
    let (owner, function, receiver, arity) = match &binding.value {
        CoreExpr::RemoteCall {
            module: owner,
            function,
            args,
            ..
        } => (owner.as_str(), function.as_str(), args.first()?, args.len()),
        CoreExpr::Call { function, args, .. } => {
            let (owner, function) = function.rsplit_once('.').unwrap_or((module, function));
            (owner, function, args.first()?, args.len())
        }
        CoreExpr::MutableReceiverCall {
            receiver,
            method,
            args,
            ..
        } => (
            "__receiver__",
            method.as_str(),
            receiver.as_ref(),
            args.len() + 1,
        ),
        _ => return None,
    };
    let CoreExpr::Var(name) = receiver else {
        return None;
    };
    let receiver_type = locals.get(name)?;
    if let Some(target) = receiver_target(function, arity, receiver_type, module, targets) {
        if owner != "__receiver__" && owner != target.module {
            return None;
        }
        let statement =
            matches!(&binding.pattern, CorePattern::Var(name) if name.starts_with("$seq"));
        return (target.mutable && (statement || target.command))
            .then(|| (name.clone(), target.command));
    }
    if owner != "__receiver__" {
        return None;
    }
    super::super::collection_intrinsic_specialization::receiver_intrinsics::typed_receiver_intrinsic(
        receiver_type,
        function,
        arity,
    )
    .filter(|(intrinsic, _)| intrinsic_receiver_command(intrinsic))
    .map(|_| (name.clone(), true))
}

fn intrinsic_receiver_command(intrinsic: &crate::terlan_typeck::CorePrimitiveIntrinsic) -> bool {
    use crate::terlan_typeck::CorePrimitiveIntrinsic as Primitive;

    matches!(
        intrinsic,
        Primitive::ListPush
            | Primitive::ListClear
            | Primitive::MapPut
            | Primitive::MapRemove
            | Primitive::MapClear
            | Primitive::SetAdd
            | Primitive::SetRemove
            | Primitive::SetClear
    )
}

fn function_results(cores: &[CoreModule]) -> HashMap<(String, usize), CoreType> {
    cores
        .iter()
        .flat_map(|core| {
            core.functions.iter().filter_map(move |function| {
                function
                    .core_return_type
                    .clone()
                    .or_else(|| core_type_from_text(&function.return_type))
                    .map(|result| {
                        (
                            (format!("{}.{}", core.module, function.name), function.arity),
                            result,
                        )
                    })
            })
        })
        .collect()
}

fn resolve_expr(
    expr: &mut CoreExpr,
    module: &str,
    variables: &HashMap<String, CoreType>,
    functions: &HashMap<(String, usize), CoreType>,
    targets: &HashMap<(String, usize), Vec<ReceiverTarget>>,
    types: &NominalTypes,
) -> super::super::NativeIrResult<()> {
    match expr {
        CoreExpr::MutableReceiverCall {
            receiver,
            method,
            args,
            ..
        } => {
            resolve_expr(receiver, module, variables, functions, targets, types)?;
            for argument in args.iter_mut() {
                resolve_expr(argument, module, variables, functions, targets, types)?;
            }
            let Some(receiver_type) =
                infer_core_type(receiver, variables, functions, targets, types, module)
            else {
                return Ok(());
            };
            let target =
                receiver_call_target(method, args, &[], &receiver_type, module, targets, types);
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
                    &[],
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
                *expr = CoreExpr::Call {
                    type_args,
                    function: callable_identity(target, module),
                    args: call_args,
                };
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
                *expr = CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall {
                    id: crate::terlan_typeck::CoreIntrinsicId::Primitive(intrinsic),
                    args: call_args,
                    return_type,
                    effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
                    span: crate::terlan_syntax::span::Span::new(0, 0),
                });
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
                    type_args: std::mem::take(type_args),
                    function: callable_identity(target, module),
                    args: std::mem::take(args),
                };
                return Ok(());
            }
            if let Some((intrinsic, return_type)) = receiver_type.as_ref().and_then(|receiver| {
                super::super::collection_intrinsic_specialization::receiver_intrinsics::typed_receiver_intrinsic(
                    receiver,
                    function,
                    args.len(),
                )
            }) {
                *expr = CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall {
                    id: crate::terlan_typeck::CoreIntrinsicId::Primitive(intrinsic),
                    args: std::mem::take(args),
                    return_type,
                    effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
                    span: crate::terlan_syntax::span::Span::new(0, 0),
                });
                return Ok(());
            }
        }
        CoreExpr::Let { bindings, body } => {
            let mut locals = variables.clone();
            let mut rewritten = Vec::with_capacity(bindings.len());
            for mut binding in std::mem::take(bindings) {
                let receiver = binding_receiver(&binding, &locals, module, targets);
                resolve_expr(
                    &mut binding.value,
                    module,
                    &locals,
                    functions,
                    targets,
                    types,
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
                if let CorePattern::Var(name) = &binding.pattern {
                    if let Some(ty) =
                        infer_core_type(&binding.value, &locals, functions, targets, types, module)
                    {
                        locals.insert(name.clone(), ty);
                    }
                }
                rewritten.push(binding);
            }
            *bindings = rewritten;
            resolve_expr(body, module, &locals, functions, targets, types)?;
        }
        CoreExpr::Call { function, args, .. } => {
            for argument in args.iter_mut() {
                resolve_expr(argument, module, variables, functions, targets, types)?;
            }
            if !function.contains('.') && !functions.contains_key(&(function.clone(), args.len())) {
                let target = args
                    .first()
                    .and_then(|receiver| {
                        infer_core_type(receiver, variables, functions, targets, types, module)
                    })
                    .and_then(|receiver_type| {
                        receiver_target(function, args.len(), &receiver_type, module, targets)
                    });
                if let Some(target) = target {
                    *function = callable_identity(target, module);
                }
            }
        }
        CoreExpr::RemoteCall { args, .. }
        | CoreExpr::ConstructorCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => {
            for argument in args.iter_mut() {
                resolve_expr(argument, module, variables, functions, targets, types)?;
            }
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
        | CoreExpr::UnaryOp { operand: base, .. }
        | CoreExpr::Cast { expr: base, .. } => {
            resolve_expr(base, module, variables, functions, targets, types)?;
        }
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
                resolve_expr(
                    &mut clause.body,
                    module,
                    variables,
                    functions,
                    targets,
                    types,
                )?;
            }
        }
        CoreExpr::Case { scrutinee, clauses } => {
            resolve_expr(scrutinee, module, variables, functions, targets, types)?;
            let scrutinee_type =
                infer_core_type(scrutinee, variables, functions, targets, types, module);
            for clause in clauses {
                let mut locals = variables.clone();
                if let Some(scrutinee_type) = &scrutinee_type {
                    super::super::generic_specialization::bind_pattern_types(
                        &clause.pattern,
                        scrutinee_type,
                        &mut locals,
                    );
                }
                if let Some(guard) = &mut clause.guard {
                    resolve_expr(guard, module, &locals, functions, targets, types)?;
                }
                resolve_expr(&mut clause.body, module, &locals, functions, targets, types)?;
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            resolve_expr(body, module, variables, functions, targets, types)?;
            for clause in of_clauses.iter_mut().chain(catch_clauses) {
                if let Some(guard) = &mut clause.guard {
                    resolve_expr(guard, module, variables, functions, targets, types)?;
                }
                resolve_expr(
                    &mut clause.body,
                    module,
                    variables,
                    functions,
                    targets,
                    types,
                )?;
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
                resolve_expr(
                    &mut after.body,
                    module,
                    variables,
                    functions,
                    targets,
                    types,
                )?;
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
            resolve_expr(expr, module, variables, functions, targets, types)?;
            for generator in generators {
                resolve_expr(
                    &mut generator.source,
                    module,
                    variables,
                    functions,
                    targets,
                    types,
                )?;
            }
            for guard in guards {
                resolve_expr(guard, module, variables, functions, targets, types)?;
            }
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

/// Uses the same visibility, generic matching and ambiguity rules during
/// contextual callback inference as during application receiver resolution.
pub(in crate::compiler::native_ir) fn receiver_callable(
    targets: &ReceiverTargets,
    method: &str,
    arity: usize,
    receiver: &CoreType,
    caller: &str,
) -> Option<String> {
    let target = receiver_target(method, arity, receiver, caller, targets)?;
    Some(format!("{}.{}", target.module, target.function))
}

/// Returns the selected receiver declaration's checked generic signature.
/// Generic specialization uses this alongside the callable identity because
/// transparent storage expansion can erase nominal parameters from the copied
/// `CoreFunction` while the receiver index still retains them.
pub(in crate::compiler::native_ir) fn receiver_signature(
    targets: &ReceiverTargets,
    method: &str,
    arity: usize,
    receiver: &CoreType,
    caller: &str,
) -> Option<(CoreType, Option<CoreType>, CoreType, Vec<String>)> {
    let target = receiver_target(method, arity, receiver, caller, targets)?;
    Some((
        target.receiver.clone(),
        target.receiver_storage.clone(),
        target.result.clone()?,
        target.generic_params.clone(),
    ))
}

/// Captures a receiver declaration's storage shape while its nominal catalog
/// is still available. This is compiler-internal type evidence, so even an
/// opaque public type may use its provider-owned body for method inference.
fn receiver_storage_type(receiver: &CoreType, types: &NominalTypes) -> Option<CoreType> {
    let (constructor, arguments) = match receiver {
        CoreType::Apply { constructor, args } => (constructor.as_str(), args.as_slice()),
        CoreType::Named(constructor) => (constructor.as_str(), &[][..]),
        _ => return None,
    };
    let declaration = types.get(constructor)?;
    if declaration.params.len() != arguments.len() {
        return None;
    }
    let substitution = declaration
        .params
        .iter()
        .cloned()
        .zip(arguments.iter().cloned())
        .collect();
    Some(super::super::generic_specialization::substitute(
        &declaration.body,
        &declaration.params,
        &substitution,
    ))
}

fn receiver_target<'a>(
    method: &str,
    arity: usize,
    receiver_type: &CoreType,
    caller_module: &str,
    targets: &'a HashMap<(String, usize), Vec<ReceiverTarget>>,
) -> Option<&'a ReceiverTarget> {
    let identity = (method.to_string(), arity);
    let matches = targets
        .get(&identity)
        .into_iter()
        .flatten()
        .filter(|target| {
            receiver_matches(target, receiver_type)
                && (target.public || target.module == caller_module)
        });
    if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() {
        eprintln!(
            "[native-aot receiver] module={caller_module} method={method}/{arity} receiver={} candidates={:?}",
            receiver_type.contract_text(),
            targets
                .get(&identity)
                .into_iter()
                .flatten()
                .map(|target| (
                    target.module.as_str(),
                    target.function.as_str(),
                    target.receiver.contract_text(),
                    target
                        .result
                        .as_ref()
                        .map(crate::terlan_typeck::CoreType::contract_text),
                    target.generic_params.as_slice(),
                    target.trait_fallback,
                    target.public,
                ))
                .collect::<Vec<_>>(),
        );
    }
    // Declared receiver methods take precedence over trait fallback, matching
    // frontend dispatch. Generated aliases can expose the same host operation.
    for trait_fallback in [false, true] {
        let mut tier = matches
            .clone()
            .filter(|target| target.trait_fallback == trait_fallback)
            .collect::<Vec<_>>();
        if !trait_fallback
            && !matches!(receiver_type, CoreType::Union(_))
            && tier
                .iter()
                .any(|target| !matches!(target.receiver, CoreType::Union(_)))
        {
            tier.retain(|target| !matches!(target.receiver, CoreType::Union(_)));
        }
        let preferred = tier
            .iter()
            .copied()
            .filter(|target| target.scope_preferred)
            .collect::<Vec<_>>();
        let exact = tier
            .iter()
            .copied()
            .filter(|target| receiver_types_match(&target.receiver, receiver_type))
            .collect::<Vec<_>>();
        let selected = if trait_fallback && !preferred.is_empty() {
            preferred
        } else if !trait_fallback && !exact.is_empty() {
            exact
        } else {
            tier
        };
        if !selected.is_empty() {
            return match selected.as_slice() {
                [target] => Some(*target),
                [first, rest @ ..] if !trait_fallback => {
                    if arity == 1 {
                        if let Some(target) = equivalent_unary_receiver(first, rest) {
                            return Some(target);
                        }
                    }
                    equivalent_receiver_alias(first, rest, arity)
                }
                _ => None,
            };
        }
    }
    None
}

fn receiver_call_target<'a>(
    method: &str,
    args: &[CoreExpr],
    type_args: &[CoreType],
    receiver_type: &CoreType,
    caller: &str,
    targets: &'a ReceiverTargets,
    types: &NominalTypes,
) -> Option<(&'a ReceiverTarget, usize)> {
    let base = receiver_target(method, args.len() + 1, receiver_type, caller, targets);
    if let ([CoreExpr::Binary(key), ..], []) = (args, type_args) {
        if let Some(target) = match base.filter(|base| !base.trait_fallback) {
            Some(base)
                if args.len() == 1
                    && indexed_receiver_refines_literal(base, receiver_type, key, types) =>
            {
                None
            }
            Some(base) => {
                fixed_key_target(base, key, args.len() + 1, targets).map(|target| (target, 1))
            }
            None => closed_key_target(method, key, args, receiver_type, targets),
        } {
            return Some(target);
        }
    }
    base.map(|target| (target, 0))
}

fn seed_receiver_callbacks(
    target: &ReceiverTarget,
    receiver: &CoreType,
    arguments: &mut [CoreExpr],
) {
    use super::super::generic_specialization::{contains_generic_parameter, substitute, unify};

    if target.callback_parameters.is_empty() {
        return;
    }
    let mut inferred = HashMap::new();
    if unify(
        &target.receiver,
        receiver,
        &target.generic_params,
        &mut inferred,
    )
    .is_err()
    {
        return;
    }
    for (index, expected) in &target.callback_parameters {
        let Some(CoreExpr::Lam {
            params,
            parameter_types,
            ..
        }) = arguments.get_mut(*index)
        else {
            continue;
        };
        if params.len() != expected.len() {
            continue;
        }
        parameter_types.resize_with(params.len(), || None);
        for (annotation, expected) in parameter_types.iter_mut().zip(expected) {
            if annotation.is_none() {
                let ty = substitute(expected, &target.generic_params, &inferred);
                if ty != CoreType::Dynamic
                    && !contains_generic_parameter(&ty, &target.generic_params)
                {
                    *annotation = Some(ty);
                }
            }
        }
    }
}

fn fixed_key_target<'a>(
    base: &ReceiverTarget,
    key: &str,
    arity: usize,
    targets: &'a ReceiverTargets,
) -> Option<&'a ReceiverTarget> {
    let operation = crate::support::js_binding_registry::registry()
        .ok()?
        .fixed_key_method(&base.module, &base.function, key, arity)?;
    projected_key_target(base, operation, arity, targets)
}

fn projected_key_target<'a>(
    base: &ReceiverTarget,
    operation: &str,
    arity: usize,
    targets: &'a ReceiverTargets,
) -> Option<&'a ReceiverTarget> {
    targets
        .get(&(operation.to_owned(), arity - 1))?
        .iter()
        .find(|target| {
            target.public && target.module == base.module && target.receiver == base.receiver
        })
}

fn closed_key_target<'a>(
    method: &str,
    key: &str,
    args: &[CoreExpr],
    receiver_type: &CoreType,
    targets: &'a ReceiverTargets,
) -> Option<(&'a ReceiverTarget, usize)> {
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let operations = registry.closed_key_methods(method, key, args.len());
    let mut candidates = operations
        .iter()
        .filter(|operation| {
            operation.matches_literals(args.iter().map(|argument| match argument {
                CoreExpr::Binary(literal) => Some(literal.as_str()),
                _ => None,
            }))
        })
        .flat_map(|operation| {
            targets
                .get(&(operation.name.clone(), operation.arity))
                .into_iter()
                .flatten()
                .filter_map(move |target| {
                    (target.public
                        && !target.trait_fallback
                        && target.module == operation.module
                        && receiver_matches(target, receiver_type))
                    .then_some((target, operation))
                })
        });
    let (first, operation) = candidates.next()?;
    let mut selected = first;
    for (target, other) in candidates {
        if !registry.equivalent_fixed_key_adapters(operation, other)
            || first.receiver != target.receiver
            || first.result != target.result
            || first.generic_params != target.generic_params
        {
            return None;
        }
        if (!target.scope_preferred, &target.module) < (!selected.scope_preferred, &selected.module)
        {
            selected = target;
        }
    }
    Some((selected, operation.consumed()))
}

fn equivalent_unary_receiver<'a>(
    first: &'a ReceiverTarget,
    rest: &[&'a ReceiverTarget],
) -> Option<&'a ReceiverTarget> {
    equivalent_receiver_targets(first, rest, |first, other| {
        crate::support::js_binding_registry::equivalent_unary_receivers(
            &first.module,
            &other.module,
            &first.function,
        )
    })
}

fn equivalent_receiver_alias<'a>(
    first: &'a ReceiverTarget,
    rest: &[&'a ReceiverTarget],
    arity: usize,
) -> Option<&'a ReceiverTarget> {
    let registry = crate::support::js_binding_registry::registry().ok()?;
    equivalent_receiver_targets(first, rest, |first, other| {
        registry.equivalent_receiver_aliases(
            (&first.module, &first.function),
            (&other.module, &other.function),
            arity,
        )
    })
}

fn equivalent_receiver_targets<'a>(
    first: &'a ReceiverTarget,
    rest: &[&'a ReceiverTarget],
    equivalent: impl Fn(&ReceiverTarget, &ReceiverTarget) -> bool,
) -> Option<&'a ReceiverTarget> {
    if first.mutable
        || first.command
        || rest.iter().any(|other| {
            other.mutable
                || other.command
                || first.receiver != other.receiver
                || first.result != other.result
                || first.generic_params != other.generic_params
                || first.field_type_bounds != other.field_type_bounds
                || first.field_key_parameters != other.field_key_parameters
                || !equivalent(first, other)
        })
    {
        return None;
    }

    std::iter::once(first)
        .chain(rest.iter().copied())
        .min_by_key(|target| (!target.scope_preferred, target.module.as_str()))
}

fn callable_identity(target: &ReceiverTarget, caller_module: &str) -> String {
    if target.module == caller_module {
        target.function.clone()
    } else {
        format!("{}.{}", target.module, target.function)
    }
}

/// Instantiates only declared generic parameters, then checks the full receiver identity.
fn receiver_matches(target: &ReceiverTarget, actual: &CoreType) -> bool {
    receiver_signature_matches(&target.receiver, actual, &target.generic_params)
        || target.receiver_storage.as_ref().is_some_and(|storage| {
            receiver_signature_matches(storage, actual, &target.generic_params)
        })
}

fn receiver_signature_matches(
    expected: &CoreType,
    actual: &CoreType,
    generic_params: &[String],
) -> bool {
    use super::super::generic_specialization::{substitute, unify};

    if receiver_types_match(expected, actual) {
        return true;
    }
    let mut substitution = HashMap::new();
    unify(expected, actual, generic_params, &mut substitution).is_ok()
        && receiver_types_match(&substitute(expected, generic_params, &substitution), actual)
}

#[cfg(test)]
#[path = "mutable_receivers_test.rs"]
mod tests;
