//! Typed overload identity normalization before NativeIR admission.

use super::super::standard_abi::{invocation, invocation_result};
use super::super::NativeIrResult;
use super::super::QualifiedFunctionIdentity as OverloadKey;
use super::*;
use crate::terlan_typeck::{core_type_contract_text, CoreTupleTypeElem};

mod alias_scope;
mod callable_lookup;
mod callback_inputs;
mod selection;
use selection::select_candidate;
mod selected_imports;
use super::super::generic_specialization::bind_pattern_types_with_projection;
mod trait_methods;
mod type_scoring;
use callable_lookup::{
    collect_callable_signatures, local_overload_candidates, lookup_signature, resolve_call_result,
    specialize_callable_result, CallableSignatures,
};
pub(crate) use selected_imports::resolve as resolve_selected_imports;
use type_scoring::{argument_contract, nominal_field_type, type_match_score};

#[derive(Clone, Debug)]
/// One source overload and its deterministic NativeIR-facing identity.
struct OverloadCandidate {
    module: String,
    selected_import: bool,
    receiver_method: bool,
    public: bool,
    trait_method: bool,
    generic_trait_method: bool,
    arity: usize,
    internal_name: String,
    parameters: Vec<CoreType>,
    result: CoreType,
    generic_params: Vec<String>,
}

#[derive(Clone)]
struct AliasBody {
    opaque: bool,
    params: Vec<String>,
    body: CoreType,
}

type AliasBodies = HashMap<String, AliasBody>;

pub(in crate::compiler::native_ir) use crate::terlan_typeck::checked_receiver_calls::RECEIVER_TYPE_EVIDENCE;

mod deferred;
pub(super) use deferred::resolve_typed_overloads;

/// Resolves collected candidates using the same lexical type propagation.
fn rewrite_application(
    cores: &mut [CoreModule],
    groups: &mut HashMap<OverloadKey, Vec<OverloadCandidate>>,
) -> NativeIrResult<()> {
    if groups.is_empty() {
        return Ok(());
    }
    let mut returns = collect_callable_signatures(cores);
    let aliases = alias_scope::collect(cores, groups, &mut returns);
    let values = callable_lookup::function_values(&returns);
    for core in cores {
        for function in &mut core.functions {
            // A bound such as Show[T] is evidence of an implementation, not a
            // concrete overload choice. Resolve the instantiated body instead.
            if !super::super::generic_specialization::generic_parameters(function).is_empty() {
                continue;
            }
            let mut environment = function
                .params
                .iter()
                .filter_map(|parameter| {
                    parameter
                        .core_ty
                        .clone()
                        .map(|ty| (parameter.name.clone(), ty))
                })
                .collect::<HashMap<_, _>>();
            for index in 0..function.clauses.len() {
                let mut clause_environment = environment.clone();
                callable_lookup::bind_function_values(
                    &core.module,
                    function,
                    &function.clauses[index],
                    &values,
                    &mut clause_environment,
                );
                let clause = &mut function.clauses[index];
                for (pattern, parameter) in
                    clause.core_patterns.iter().flatten().zip(&function.params)
                {
                    if let Some(ty) = &parameter.core_ty {
                        bind_local_pattern(
                            pattern,
                            Some(ty),
                            &mut clause_environment,
                            &core.module,
                            &aliases,
                        );
                    }
                }
                if let Some(guard) = &mut clause.guard {
                    if let Some(expr) = &mut guard.core_expr {
                        rewrite_expr(
                            expr,
                            &core.module,
                            &mut clause_environment,
                            groups,
                            &returns,
                            &aliases,
                        )?;
                    }
                }
                if let Some(expr) = &mut clause.body.core_expr {
                    rewrite_expr(
                        expr,
                        &core.module,
                        &mut clause_environment,
                        groups,
                        &returns,
                        &aliases,
                    )?;
                }
            }
            environment.clear();
        }
    }
    Ok(())
}

/// Collects only callable groups that contain multiple distinct type vectors.
fn collect_overload_groups(cores: &[CoreModule]) -> HashMap<OverloadKey, Vec<OverloadCandidate>> {
    let mut groups = HashMap::<OverloadKey, Vec<OverloadCandidate>>::new();
    for core in cores {
        for function in &core.functions {
            let Some(candidate) = OverloadCandidate::from_function(&core.module, function) else {
                continue;
            };
            groups
                .entry((core.module.clone(), function.name.clone(), function.arity))
                .or_default()
                .push(candidate);
        }
    }

    groups.retain(|(_, name, _), candidates| {
        if candidates.len() < 2 {
            return false;
        }
        candidates.sort_by_key(|candidate| parameter_contract(&candidate.parameters));
        // Preserve duplicate declarations for the ordinary admission diagnostic.
        if candidates
            .windows(2)
            .any(|pair| pair[0].parameters == pair[1].parameters)
        {
            return false;
        }
        for (index, candidate) in candidates.iter_mut().enumerate() {
            candidate.internal_name = format!("{name}__terlan_overload_{index}");
        }
        true
    });
    groups
}

/// Renames declarations by matching their complete parameter contracts.
fn rename_overload_declarations(
    cores: &mut [CoreModule],
    groups: &HashMap<OverloadKey, Vec<OverloadCandidate>>,
) -> Result<(), String> {
    for core in cores {
        let occupied = core
            .functions
            .iter()
            .map(|function| (function.name.clone(), function.arity))
            .collect::<HashSet<_>>();
        for function in &mut core.functions {
            let Some(candidates) =
                groups.get(&(core.module.clone(), function.name.clone(), function.arity))
            else {
                continue;
            };
            let parameters = function
                .params
                .iter()
                .map(|parameter| parameter.core_ty.clone())
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| {
                    format!(
                        "error[native_ir.overload_type]: `{}` has an untyped overload parameter",
                        function.name
                    )
                })?;
            let candidate = candidates
                .iter()
                .find(|candidate| candidate.parameters == parameters)
                .ok_or_else(|| {
                    format!(
                        "error[native_ir.overload_identity]: `{}` has no retained typed overload identity",
                        function.name
                    )
                })?;
            if occupied.contains(&(candidate.internal_name.clone(), candidate.arity)) {
                return Err(format!(
                    "error[native_ir.overload_name_collision]: generated identity `{}` collides with a source function",
                    candidate.internal_name
                ));
            }
            function.name.clone_from(&candidate.internal_name);
        }
    }
    Ok(())
}

fn bind_local_pattern(
    pattern: &crate::terlan_typeck::CorePattern,
    ty: Option<&CoreType>,
    scope: &mut HashMap<String, CoreType>,
    module: &str,
    aliases: &AliasBodies,
) {
    pattern.visit_bindings(|name, _| {
        scope.remove(name);
    });
    if let Some(ty) = ty {
        bind_pattern_types_with_projection(pattern, ty, scope, module, &|value| {
            type_scoring::pattern_representation(value, module, aliases)
        });
    }
}

/// Rewrites nested calls and returns the best retained expression type.
fn rewrite_expr(
    expr: &mut CoreExpr,
    current_module: &str,
    environment: &mut HashMap<String, CoreType>,
    groups: &HashMap<OverloadKey, Vec<OverloadCandidate>>,
    returns: &CallableSignatures,
    aliases: &AliasBodies,
) -> Result<Option<CoreType>, String> {
    let inferred = match expr {
        CoreExpr::Int(value) => Some(CoreType::IntLiteral(*value)),
        CoreExpr::Float(_) => Some(CoreType::Float),
        CoreExpr::Binary(_) => Some(CoreType::String),
        CoreExpr::Atom(value) => Some(CoreType::atom_value(value)),
        CoreExpr::Var(name) => environment
            .get(name)
            .cloned()
            .or_else(|| CoreType::implicit_value(name)),
        CoreExpr::Cast { expr, target_type } => {
            let actual = rewrite_expr(expr, current_module, environment, groups, returns, aliases)?;
            type_scoring::refine_representation(target_type, actual, current_module, aliases);
            Some(target_type.clone())
        }
        CoreExpr::List(items) => {
            let item_types =
                rewrite_items(items, current_module, environment, groups, returns, aliases)?;
            type_scoring::list_type(item_types)
        }
        CoreExpr::ListCons { head, tail } => {
            let head = rewrite_expr(head, current_module, environment, groups, returns, aliases)?;
            let tail = rewrite_expr(tail, current_module, environment, groups, returns, aliases)?;
            match tail {
                Some(CoreType::List(item)) if *item == CoreType::Never => {
                    type_scoring::list_type([head])
                }
                Some(CoreType::List(item)) => Some(CoreType::List(item)),
                _ => None,
            }
        }
        CoreExpr::Tuple(items) => {
            let item_types =
                rewrite_items(items, current_module, environment, groups, returns, aliases)?;
            item_types
                .into_iter()
                .map(|item| item.map(CoreTupleTypeElem::Type))
                .collect::<Option<Vec<_>>>()
                .map(CoreType::Tuple)
        }
        CoreExpr::Array(items) => {
            let item_types =
                rewrite_items(items, current_module, environment, groups, returns, aliases)?;
            type_scoring::array_element_type(item_types)
                .map(|item| super::super::collections::array_type(items.len(), item))
        }
        CoreExpr::Call {
            function,
            type_args,
            args,
        } => {
            let mut argument_types = if callback_inputs::has_callback(args, environment) {
                let signature = callback_inputs::unique_signature(
                    local_overload_candidates(current_module, function, args.len(), groups),
                    returns,
                    || lookup_signature(current_module, function, args.len(), returns),
                );
                callback_inputs::rewrite(
                    args,
                    signature,
                    current_module,
                    returns,
                    aliases,
                    |arg| rewrite_expr(arg, current_module, environment, groups, returns, aliases),
                )?
            } else {
                rewrite_items(args, current_module, environment, groups, returns, aliases)?
            };
            // Before specialization a lexical callback can still be a named call.
            if let Some(result) = environment
                .get(function)
                .and_then(|ty| invocation_result(ty, args.len()))
            {
                return Ok(Some(result));
            }
            // Built-in indexing is closed by collection/aggregate lowering.
            // An imported package trait must not capture these synthetic calls.
            if function == "IndexGet.get_at" && args.len() == 2 {
                if let Some(base) = argument_types.first().and_then(Option::as_ref) {
                    let projected = super::super::collections::projection_type(base, &args[1]);
                    if projected.is_some() || matches!(base, CoreType::Tuple(_)) {
                        return Ok(projected.cloned());
                    }
                }
            }
            if let Some(candidates) =
                local_overload_candidates(current_module, function, args.len(), groups)
            {
                // Selected-import rewriting also traverses unrelated calls.
                // Only consume the witness when choosing the actual target.
                let receiver_only = receiver_type_evidence(type_args).is_some();
                type_scoring::refine_receiver(type_args, &mut argument_types, aliases);
                let selected = select_candidate(
                    candidates,
                    receiver_only,
                    &argument_types,
                    function,
                    current_module,
                    aliases,
                )?;
                callable_lookup::retain_callback_types(
                    &selected.parameters,
                    args,
                    &mut argument_types,
                    current_module,
                    environment,
                    returns,
                );
                let result = Some(specialize_callable_result(
                    &selected.parameters,
                    &selected.result,
                    &selected.generic_params,
                    type_args,
                    &argument_types,
                    aliases,
                ));
                if crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic(
                    &selected.module,
                    &selected.internal_name,
                    args.len(),
                )
                .is_some()
                {
                    *expr = crate::terlan_typeck::core_intrinsic_lowering::core_intrinsic_expr_from_parts(
                        &selected.module, &selected.internal_name, std::mem::take(args),
                        crate::terlan_syntax::span::Span { start: 0, end: 0 },
                    ).expect("registered selected primitive retains its lowering");
                } else {
                    *function = if selected.module == current_module {
                        selected.internal_name.clone()
                    } else {
                        format!("{}.{}", selected.module, selected.internal_name)
                    };
                }
                result
            } else {
                let signature = lookup_signature(current_module, function, args.len(), returns);
                if let Some(signature) = signature {
                    callable_lookup::retain_callback_types(
                        &signature.parameters,
                        args,
                        &mut argument_types,
                        current_module,
                        environment,
                        returns,
                    );
                }
                resolve_call_result(
                    signature,
                    type_args,
                    args,
                    &mut argument_types,
                    current_module,
                    groups,
                    aliases,
                )?
            }
        }
        CoreExpr::RemoteCall {
            module,
            function,
            type_args,
            args,
        } => {
            let mut argument_types = if callback_inputs::has_callback(args, environment) {
                let signature = callback_inputs::unique_signature(
                    groups
                        .get(&(module.clone(), function.clone(), args.len()))
                        .map(Vec::as_slice),
                    returns,
                    || returns.get(&(module.clone(), function.clone(), args.len())),
                );
                callback_inputs::rewrite(
                    args,
                    signature,
                    current_module,
                    returns,
                    aliases,
                    |arg| rewrite_expr(arg, current_module, environment, groups, returns, aliases),
                )?
            } else {
                rewrite_items(args, current_module, environment, groups, returns, aliases)?
            };
            if let Some(candidates) = groups.get(&(module.clone(), function.clone(), args.len())) {
                // Selected-import rewriting also traverses unrelated calls.
                // Only consume the witness when choosing the actual target.
                let receiver_only = receiver_type_evidence(type_args).is_some();
                type_scoring::refine_receiver(type_args, &mut argument_types, aliases);
                let selected = select_candidate(
                    candidates,
                    receiver_only,
                    &argument_types,
                    function,
                    current_module,
                    aliases,
                )?;
                callable_lookup::retain_callback_types(
                    &selected.parameters,
                    args,
                    &mut argument_types,
                    current_module,
                    environment,
                    returns,
                );
                function.clone_from(&selected.internal_name);
                module.clone_from(&selected.module);
                Some(specialize_callable_result(
                    &selected.parameters,
                    &selected.result,
                    &selected.generic_params,
                    type_args,
                    &argument_types,
                    aliases,
                ))
            } else {
                let signature = returns.get(&(module.clone(), function.clone(), args.len()));
                if let Some(signature) = signature {
                    callable_lookup::retain_callback_types(
                        &signature.parameters,
                        args,
                        &mut argument_types,
                        current_module,
                        environment,
                        returns,
                    );
                }
                resolve_call_result(
                    signature,
                    type_args,
                    args,
                    &mut argument_types,
                    current_module,
                    groups,
                    aliases,
                )?
            }
        }
        CoreExpr::Let { bindings, body } => {
            let mut nested = environment.clone();
            let mut pending = bindings.as_mut_slice();
            while let Some((binding, rest)) = pending.split_first_mut() {
                pending = rest;
                let mut value_type = rewrite_expr(
                    &mut binding.value,
                    current_module,
                    &mut nested,
                    groups,
                    returns,
                    aliases,
                )?;
                if matches!(&value_type, Some(CoreType::Arrow { .. })) {
                    let solved = super::super::generic_specialization::infer_returned_callback(
                        binding,
                        pending,
                        body,
                        &nested,
                        |function, arity| {
                            let signature =
                                lookup_signature(current_module, function, arity, returns)?;
                            Some((&signature.generic_params, value_type.as_ref()?))
                        },
                        |actual, locals| {
                            rewrite_expr(
                                &mut actual.clone(),
                                current_module,
                                &mut locals.clone(),
                                groups,
                                returns,
                                aliases,
                            )
                            .ok()
                            .flatten()
                        },
                        |pattern, ty, locals| {
                            bind_local_pattern(pattern, Some(ty), locals, current_module, aliases)
                        },
                    );
                    // Preserve the original call until specialization knows
                    // the physical representation of each argument.
                    if let Some((result, _)) = solved {
                        value_type = Some(result);
                    }
                }
                bind_local_pattern(
                    &binding.pattern,
                    value_type.as_ref(),
                    &mut nested,
                    current_module,
                    aliases,
                );
            }
            rewrite_expr(body, current_module, &mut nested, groups, returns, aliases)?
        }
        CoreExpr::UnaryOp { operator, operand } => {
            let operand = rewrite_expr(
                operand,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?;
            match (operator.as_str(), operand) {
                ("not", _) => Some(CoreType::Bool),
                (_, Some(CoreType::IntLiteral(_))) => Some(CoreType::Int),
                (_, other) => other,
            }
        }
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => {
            let left = rewrite_expr(left, current_module, environment, groups, returns, aliases)?;
            let right = rewrite_expr(right, current_module, environment, groups, returns, aliases)?;
            super::super::expression::infer_core_binary_type(operator, left, right)
        }
        CoreExpr::If { clauses } => {
            let mut branch_types = Vec::new();
            for clause in clauses {
                rewrite_expr(
                    &mut clause.condition,
                    current_module,
                    environment,
                    groups,
                    returns,
                    aliases,
                )?;
                branch_types.push(rewrite_expr(
                    &mut clause.body,
                    current_module,
                    environment,
                    groups,
                    returns,
                    aliases,
                )?);
            }
            type_scoring::alternatives(branch_types)
        }
        CoreExpr::Case { scrutinee, clauses } => {
            let scrutinee_type = rewrite_expr(
                scrutinee,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?;
            let mut branch_types = Vec::new();
            for clause in clauses {
                let mut nested = environment.clone();
                bind_local_pattern(
                    &clause.pattern,
                    scrutinee_type.as_ref(),
                    &mut nested,
                    current_module,
                    aliases,
                );
                if let Some(guard) = &mut clause.guard {
                    rewrite_expr(guard, current_module, &mut nested, groups, returns, aliases)?;
                }
                branch_types.push(rewrite_expr(
                    &mut clause.body,
                    current_module,
                    &mut nested,
                    groups,
                    returns,
                    aliases,
                )?);
            }
            type_scoring::alternatives(branch_types)
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            let protected =
                rewrite_expr(body, current_module, environment, groups, returns, aliases)?;
            let mut branch_types = Vec::new();
            if of_clauses.is_empty() {
                branch_types.push(protected.clone());
            }
            for (clauses, subject) in
                CoreType::try_subjects(of_clauses, catch_clauses, protected.as_ref())
            {
                for clause in clauses {
                    let mut nested = environment.clone();
                    bind_local_pattern(
                        &clause.pattern,
                        subject,
                        &mut nested,
                        current_module,
                        aliases,
                    );
                    if let Some(guard) = &mut clause.guard {
                        rewrite_expr(guard, current_module, &mut nested, groups, returns, aliases)?;
                    }
                    branch_types.push(rewrite_expr(
                        &mut clause.body,
                        current_module,
                        &mut nested,
                        groups,
                        returns,
                        aliases,
                    )?);
                }
            }
            if let Some(after) = after_clause {
                rewrite_expr(
                    &mut after.trigger,
                    current_module,
                    environment,
                    groups,
                    returns,
                    aliases,
                )?;
                rewrite_expr(
                    &mut after.body,
                    current_module,
                    environment,
                    groups,
                    returns,
                    aliases,
                )?;
            }
            type_scoring::alternatives(branch_types)
        }
        CoreExpr::Index { base, index } => {
            let base = rewrite_expr(base, current_module, environment, groups, returns, aliases)?;
            rewrite_expr(index, current_module, environment, groups, returns, aliases)?;
            base.as_ref()
                .and_then(|ty| super::super::collections::projection_type(ty, index))
                .cloned()
        }
        CoreExpr::ConstructorCall {
            constructor,
            constructor_identity,
            type_args,
            args,
        } => {
            let identity = constructor_identity.as_deref().unwrap_or(constructor);
            // A short spelling can be shared by multiple providers. A
            // constructor in the current module still identifies its own
            // declaration, including when a standard type has the same name.
            let local;
            let identity = if !identity.contains('.') && !aliases.contains_key(identity) {
                local = format!("{current_module}.{identity}");
                if aliases.contains_key(&local) {
                    &local
                } else {
                    identity
                }
            } else {
                identity
            };
            if let Some(decl) = aliases.get(identity).filter(|d| {
                !d.params.is_empty() && !d.opaque && matches!(d.body, CoreType::Struct { .. })
            }) {
                return callback_inputs::rewrite_record(
                    identity,
                    args.iter_mut().map(|value| (None, value)),
                    decl,
                    current_module,
                    returns,
                    aliases,
                    |arg| rewrite_expr(arg, current_module, environment, groups, returns, aliases),
                );
            }
            let arguments =
                rewrite_items(args, current_module, environment, groups, returns, aliases)?;
            type_scoring::tagged_constructor(identity, type_args, &arguments, aliases)
                .or_else(|| Some(CoreType::Named(identity.to_owned())))
        }
        CoreExpr::RecordConstruct { name, fields } => {
            let declaration = aliases.get(name).filter(|alias| !alias.params.is_empty());
            let mut rewrite = |value: &mut CoreExpr| {
                rewrite_expr(value, current_module, environment, groups, returns, aliases)
            };
            let Some(decl) = declaration else {
                for field in fields {
                    rewrite(&mut field.value)?;
                }
                return Ok(Some(CoreType::Named(name.clone())));
            };
            return callback_inputs::rewrite_record(
                name,
                fields
                    .iter_mut()
                    .map(|field| (Some(field.key.as_str()), &mut field.value)),
                decl,
                current_module,
                returns,
                aliases,
                rewrite,
            );
        }
        CoreExpr::TemplateInstantiate { fields, .. } => {
            rewrite_fields(
                fields,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?;
            // A template name identifies the renderer. Its value is the typed
            // HTML fragment, even before rendering lowers to string operations.
            Some(CoreType::Named("std.template.Template.Html".into()))
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            let base = rewrite_expr(base, current_module, environment, groups, returns, aliases)?;
            rewrite_fields(
                fields,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?;
            base
        }
        CoreExpr::FieldAccess { base, field } | CoreExpr::RecordAccess { base, field, .. } => {
            let base_type =
                rewrite_expr(base, current_module, environment, groups, returns, aliases)?;
            base_type.and_then(|base_type| nominal_field_type(&base_type, field, aliases, 0))
        }
        CoreExpr::Map(fields) => {
            let mut types = Vec::with_capacity(fields.len());
            for field in fields {
                let value = rewrite_expr(
                    &mut field.value,
                    current_module,
                    environment,
                    groups,
                    returns,
                    aliases,
                )?;
                types.push(value.map(|value| crate::terlan_typeck::CoreMapTypeField {
                    key: field.key.clone(),
                    operator: if field.required { ":" } else { "?:" }.into(),
                    readonly: false,
                    value,
                }));
            }
            // Compare list element types by field identity. The expressions
            // above must retain source evaluation order.
            types
                .into_iter()
                .collect::<Option<Vec<_>>>()
                .map(|mut fields| {
                    fields.sort_unstable_by(|a, b| a.key.cmp(&b.key));
                    CoreType::Map(fields)
                })
        }
        CoreExpr::Intrinsic(call) => {
            use super::super::collection_intrinsic_specialization::receiver_intrinsics;
            let arguments = rewrite_items(
                &mut call.args,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?;
            Some(receiver_intrinsics::overload_result(call, &arguments))
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            rewrite_expr(
                receiver,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?;
            rewrite_items(args, current_module, environment, groups, returns, aliases)?;
            None
        }
        CoreExpr::FunctionCall { callee, args } => {
            let callable = rewrite_expr(
                callee,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?;
            rewrite_items(args, current_module, environment, groups, returns, aliases)?;
            callable
                .as_ref()
                .and_then(|ty| invocation_result(ty, args.len()))
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            let mut locals = environment.clone();
            for generator in generators {
                let source = rewrite_expr(
                    &mut generator.source,
                    current_module,
                    &mut locals,
                    groups,
                    returns,
                    aliases,
                )?;
                super::super::collection_intrinsic_specialization::bind_generator(
                    &generator.pattern,
                    source.as_ref(),
                    &mut locals,
                );
            }
            rewrite_items(
                guards,
                current_module,
                &mut locals,
                groups,
                returns,
                aliases,
            )?;
            rewrite_expr(expr, current_module, &mut locals, groups, returns, aliases)?
                .map(|item| CoreType::List(Box::new(item)))
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            rewrite_items(args, current_module, environment, groups, returns, aliases)?;
            rewrite_expr(
                record,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?
        }
        CoreExpr::SqlQuery {
            parameters,
            result_core_type,
            ..
        } => {
            rewrite_items(
                parameters,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?;
            Some(result_core_type.clone())
        }
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => {
            let mut locals = super::super::generic_specialization::lambda_type_scope(
                params,
                parameter_types,
                environment,
            );
            let result = rewrite_expr(body, current_module, &mut locals, groups, returns, aliases)?;
            super::super::generic_specialization::lambda_signature(params, parameter_types, result)
        }
        CoreExpr::RemoteFunRef {
            module,
            function,
            arity,
        } => returns
            .get(&(module.clone(), function.clone(), *arity))
            .and_then(callable_lookup::CallableSignature::concrete_arrow),
    };
    Ok(inferred)
}

/// Rewrites a homogeneous expression list and returns parallel inferred types.
fn rewrite_items(
    items: &mut [CoreExpr],
    current_module: &str,
    environment: &mut HashMap<String, CoreType>,
    groups: &HashMap<OverloadKey, Vec<OverloadCandidate>>,
    returns: &CallableSignatures,
    aliases: &AliasBodies,
) -> Result<Vec<Option<CoreType>>, String> {
    items
        .iter_mut()
        .map(|item| rewrite_expr(item, current_module, environment, groups, returns, aliases))
        .collect()
}

/// Rewrites values stored in record-shaped expression fields.
fn rewrite_fields(
    fields: &mut [crate::terlan_typeck::CoreRecordExprField],
    current_module: &str,
    environment: &mut HashMap<String, CoreType>,
    groups: &HashMap<OverloadKey, Vec<OverloadCandidate>>,
    returns: &CallableSignatures,
    aliases: &AliasBodies,
) -> Result<(), String> {
    for field in fields {
        rewrite_expr(
            &mut field.value,
            current_module,
            environment,
            groups,
            returns,
            aliases,
        )?;
    }
    Ok(())
}

/// Receiver dispatch prefixes the type arguments with a private witness.
/// Contextual inference borrows this prefix before rewriting consumes it.
pub(in crate::compiler::native_ir) fn receiver_type_evidence(
    type_args: &[CoreType],
) -> Option<&CoreType> {
    let CoreType::Apply { constructor, args } = type_args.first()? else {
        return None;
    };
    (constructor == RECEIVER_TYPE_EVIDENCE && args.len() == 1).then(|| &args[0])
}

pub(in crate::compiler::native_ir) fn take_receiver_type_evidence(
    type_args: &mut Vec<CoreType>,
) -> Option<CoreType> {
    receiver_type_evidence(type_args)?;
    let CoreType::Apply { mut args, .. } = type_args.remove(0) else {
        unreachable!("checked receiver evidence shape changed")
    };
    args.pop()
}

/// Renders one deterministic parameter-vector contract for sorting/errors.
fn parameter_contract(parameters: &[CoreType]) -> String {
    parameters
        .iter()
        .map(|parameter| core_type_contract_text(Some(parameter)))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
#[path = "receiver_filter_test.rs"]
mod receiver_filter_test;
#[cfg(test)]
#[path = "overloads_test.rs"]
mod tests;
#[cfg(test)]
#[path = "trait_bound_applied_union_test.rs"]
mod trait_bound_applied_union_test;
