//! Typed overload identity normalization before NativeIR admission.

use super::super::NativeIrResult;
use super::super::QualifiedFunctionIdentity as OverloadKey;
use super::*;
use crate::terlan_typeck::{core_type_contract_text, CoreTupleTypeElem};

mod callable_lookup;
mod patterns;
mod selected_imports;
use patterns::bind_pattern_type;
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
    private_trait_impl: bool,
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
    params: Vec<String>,
    body: CoreType,
}

type AliasBodies = HashMap<String, AliasBody>;

pub(in crate::compiler::native_ir) const RECEIVER_TYPE_EVIDENCE: &str = "$terlan.receiver.evidence";

mod deferred;
pub(super) use deferred::resolve_typed_overloads;

/// Resolves collected candidates using the same lexical type propagation.
fn rewrite_application(
    cores: &mut [CoreModule],
    groups: &HashMap<OverloadKey, Vec<OverloadCandidate>>,
) -> NativeIrResult<()> {
    if groups.is_empty() {
        return Ok(());
    }
    let aliases = collect_alias_bodies(cores);
    let returns = collect_callable_signatures(cores);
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
            for clause in &mut function.clauses {
                let mut clause_environment = environment.clone();
                for (pattern, parameter) in
                    clause.core_patterns.iter().flatten().zip(&function.params)
                {
                    if let Some(ty) = &parameter.core_ty {
                        bind_pattern_type(pattern, ty, &mut clause_environment);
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

/// Collects transparent type aliases used during overload matching.
fn collect_alias_bodies(cores: &[CoreModule]) -> AliasBodies {
    let mut aliases = HashMap::new();
    for core in cores {
        for declaration in &core.types {
            if let Some(body) = &declaration.core_body {
                let alias = AliasBody {
                    params: declaration.params.clone(),
                    body: body.clone(),
                };
                aliases.insert(declaration.name.clone(), alias.clone());
                aliases.insert(format!("{}.{}", core.module, declaration.name), alias);
            }
        }
    }
    aliases
}

/// Collects only callable groups that contain multiple distinct type vectors.
fn collect_overload_groups(
    cores: &[CoreModule],
) -> Result<HashMap<OverloadKey, Vec<OverloadCandidate>>, String> {
    let mut declarations =
        HashMap::<OverloadKey, Vec<(Vec<CoreType>, CoreType, Vec<String>)>>::new();
    for core in cores {
        for function in &core.functions {
            let Some(parameters) = function
                .params
                .iter()
                .map(|parameter| parameter.core_ty.clone())
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let Some(result) = function.core_return_type.clone() else {
                continue;
            };
            declarations
                .entry((core.module.clone(), function.name.clone(), function.arity))
                .or_default()
                .push((
                    parameters,
                    result,
                    super::super::generic_specialization::generic_parameters(function),
                ));
        }
    }

    let mut groups = HashMap::new();
    for ((module, name, arity), mut signatures) in declarations {
        signatures.sort_by_key(|signature| parameter_contract(&signature.0));
        if signatures.len() < 2 {
            continue;
        }
        if signatures.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            // Exact duplicates are not overloads. Leave their source identities
            // intact so application admission reports its established diagnostic.
            continue;
        }
        let candidates = signatures
            .into_iter()
            .enumerate()
            .map(
                |(index, (parameters, result, generic_params))| OverloadCandidate {
                    module: module.clone(),
                    selected_import: false,
                    private_trait_impl: false,
                    trait_method: false,
                    generic_trait_method: false,
                    arity,
                    internal_name: format!("{name}__terlan_overload_{index}"),
                    parameters,
                    result,
                    generic_params,
                },
            )
            .collect();
        groups.insert((module, name, arity), candidates);
    }
    Ok(groups)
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
        CoreExpr::Int(_) => Some(CoreType::Int),
        CoreExpr::Float(_) => Some(CoreType::Float),
        CoreExpr::Binary(_) => Some(CoreType::String),
        CoreExpr::Atom(value) if matches!(value.as_str(), "true" | "false") => Some(CoreType::Bool),
        CoreExpr::Atom(value) => Some(CoreType::AtomLiteral(value.clone())),
        CoreExpr::Var(name) if matches!(name.as_str(), "true" | "false") => Some(CoreType::Bool),
        CoreExpr::Var(name) => environment.get(name).cloned(),
        CoreExpr::Cast { expr, target_type } => {
            rewrite_expr(expr, current_module, environment, groups, returns, aliases)?;
            Some(target_type.clone())
        }
        CoreExpr::List(items) => {
            let item_types =
                rewrite_items(items, current_module, environment, groups, returns, aliases)?;
            Some(CoreType::List(Box::new(common_type(&item_types))))
        }
        CoreExpr::ListCons { head, tail } => {
            let head = rewrite_expr(head, current_module, environment, groups, returns, aliases)?;
            let tail = rewrite_expr(tail, current_module, environment, groups, returns, aliases)?;
            match tail {
                Some(CoreType::List(item)) => Some(CoreType::List(item)),
                _ => head.map(|item| CoreType::List(Box::new(item))),
            }
        }
        CoreExpr::Tuple(items) => {
            let item_types =
                rewrite_items(items, current_module, environment, groups, returns, aliases)?;
            Some(CoreType::Tuple(
                item_types
                    .into_iter()
                    .map(|item| CoreTupleTypeElem::Type(item.unwrap_or(CoreType::Dynamic)))
                    .collect(),
            ))
        }
        CoreExpr::Array(items) => {
            let item_types =
                rewrite_items(items, current_module, environment, groups, returns, aliases)?;
            Some(CoreType::Apply {
                constructor: "Array".to_string(),
                args: vec![common_type(&item_types)],
            })
        }
        CoreExpr::Call {
            function,
            type_args,
            args,
        } => {
            let mut argument_types =
                rewrite_items(args, current_module, environment, groups, returns, aliases)?;
            // Before specialization a lexical callback can still be a named call.
            if let Some(CoreType::Arrow {
                params,
                return_type,
            }) = environment.get(function)
            {
                if params.len() == args.len() {
                    return Ok(Some((**return_type).clone()));
                }
            }
            type_scoring::refine_receiver(type_args, &mut argument_types, aliases);
            // Built-in indexing is closed by collection/aggregate lowering.
            // An imported package trait must not capture these synthetic calls.
            if function == "IndexGet.get_at" && args.len() == 2 {
                match argument_types.first().and_then(Option::as_ref) {
                    Some(CoreType::List(element)) => return Ok(Some(*element.clone())),
                    Some(CoreType::Apply { constructor, args })
                        if constructor == "Array"
                            || constructor.rsplit('.').next() == Some("List") =>
                    {
                        return Ok(args.last().cloned());
                    }
                    Some(CoreType::Tuple(_)) => return Ok(None),
                    _ => {}
                }
            }
            if let Some(candidates) =
                local_overload_candidates(current_module, function, args.len(), groups)
            {
                let selected = select_candidate(
                    candidates,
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
            let mut argument_types =
                rewrite_items(args, current_module, environment, groups, returns, aliases)?;
            type_scoring::refine_receiver(type_args, &mut argument_types, aliases);
            if let Some(candidates) = groups.get(&(module.clone(), function.clone(), args.len())) {
                let selected = select_candidate(
                    candidates,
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
            for binding in bindings {
                let value_type = rewrite_expr(
                    &mut binding.value,
                    current_module,
                    &mut nested,
                    groups,
                    returns,
                    aliases,
                )?;
                if let Some(value_type) = value_type {
                    bind_pattern_type(&binding.pattern, &value_type, &mut nested);
                }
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
            if operator == "not" {
                Some(CoreType::Bool)
            } else {
                operand
            }
        }
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => {
            let left = rewrite_expr(left, current_module, environment, groups, returns, aliases)?;
            let right = rewrite_expr(right, current_module, environment, groups, returns, aliases)?;
            if matches!(
                operator.as_str(),
                "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or"
            ) {
                Some(CoreType::Bool)
            } else {
                left.or(right)
            }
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
            Some(common_type(&branch_types))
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
                if let Some(scrutinee_type) = &scrutinee_type {
                    bind_pattern_type(&clause.pattern, scrutinee_type, &mut nested);
                }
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
            Some(common_type(&branch_types))
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            let mut branch_types = vec![rewrite_expr(
                body,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?];
            for clause in of_clauses.iter_mut().chain(catch_clauses.iter_mut()) {
                if let Some(guard) = &mut clause.guard {
                    rewrite_expr(guard, current_module, environment, groups, returns, aliases)?;
                }
                branch_types.push(rewrite_expr(
                    &mut clause.body,
                    current_module,
                    environment,
                    groups,
                    returns,
                    aliases,
                )?);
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
            Some(common_type(&branch_types))
        }
        CoreExpr::Index { base, index } => {
            let base = rewrite_expr(base, current_module, environment, groups, returns, aliases)?;
            rewrite_expr(index, current_module, environment, groups, returns, aliases)?;
            match base {
                Some(CoreType::List(item)) => Some(*item),
                _ => None,
            }
        }
        CoreExpr::ConstructorCall {
            constructor,
            constructor_identity,
            type_args,
            args,
        } => {
            let arguments =
                rewrite_items(args, current_module, environment, groups, returns, aliases)?;
            let identity = constructor_identity.as_deref().unwrap_or(constructor);
            type_scoring::tagged_constructor(identity, type_args, &arguments, aliases)
                .or_else(|| Some(CoreType::Named(constructor.clone())))
        }
        CoreExpr::RecordConstruct { name, fields } => {
            let declaration = aliases.get(name).filter(|alias| !alias.params.is_empty());
            let mut actuals = Vec::new();
            for field in fields {
                let actual = rewrite_expr(
                    &mut field.value,
                    current_module,
                    environment,
                    groups,
                    returns,
                    aliases,
                )?;
                if declaration.is_some() {
                    actuals.push((field.key.as_str(), actual));
                }
            }
            declaration
                .and_then(|decl| type_scoring::record_application(name, decl, &actuals))
                .or_else(|| Some(CoreType::Named(name.clone())))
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
                types.push(crate::terlan_typeck::CoreMapTypeField {
                    key: field.key.clone(),
                    operator: if field.required { ":" } else { "?:" }.into(),
                    readonly: false,
                    value: value.unwrap_or(CoreType::Dynamic),
                });
            }
            // Compare list element types by field identity. The expressions
            // above must retain source evaluation order.
            types.sort_unstable_by(|a, b| a.key.cmp(&b.key));
            Some(CoreType::Map(types))
        }
        CoreExpr::Intrinsic(call) => {
            rewrite_items(
                &mut call.args,
                current_module,
                environment,
                groups,
                returns,
                aliases,
            )?;
            Some(call.return_type.clone())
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
            match callable {
                Some(CoreType::Arrow {
                    params,
                    return_type,
                }) if params.len() == args.len() => Some(*return_type),
                _ => None,
            }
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
            rewrite_expr(body, current_module, &mut locals, groups, returns, aliases)?;
            None
        }
        CoreExpr::RemoteFunRef { .. } => None,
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

/// Selects the unique most-specific candidate accepted by inferred arguments.
fn select_candidate<'a>(
    candidates: &'a [OverloadCandidate],
    arguments: &[Option<CoreType>],
    source_name: &str,
    current_module: &str,
    aliases: &AliasBodies,
) -> Result<&'a OverloadCandidate, String> {
    if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() {
        eprintln!(
            "[native-aot overload] module={current_module} call={source_name}/{} arguments={} candidates={:?}",
            arguments.len(),
            argument_contract(arguments),
            candidates
                .iter()
                .map(|candidate| (
                    candidate.module.as_str(),
                    candidate.internal_name.as_str(),
                    candidate
                        .parameters
                        .iter()
                        .map(CoreType::contract_text)
                        .collect::<Vec<_>>(),
                    candidate.selected_import,
                    candidate.private_trait_impl,
                    candidate.trait_method,
                    candidate.generic_trait_method,
                ))
                .collect::<Vec<_>>(),
        );
    }
    // A single explicit import has already been selected and typechecked by the
    // frontend. Likewise, a unique trait template's generic arguments are
    // checked by monomorphization. Neither needs overload scoring here.
    if let [candidate] = candidates {
        if (candidate.selected_import || candidate.trait_method)
            && (!candidate.private_trait_impl || candidate.module == current_module)
        {
            return Ok(candidate);
        }
    }
    let mut matches = candidates
        .iter()
        .filter_map(|candidate| {
            if candidate.private_trait_impl && candidate.module != current_module {
                return None;
            }
            let mut score = 0usize;
            let mut substitution = HashMap::new();
            for (expected, actual) in candidate.parameters.iter().zip(arguments) {
                let Some(actual) = actual else {
                    continue;
                };
                if let Some(value) = type_match_score(expected, actual, aliases) {
                    score += value;
                } else if !candidate.generic_params.is_empty() {
                    super::super::generic_specialization::unify(
                        expected,
                        actual,
                        &candidate.generic_params,
                        &mut substitution,
                    )
                    .ok()?;
                } else {
                    return None;
                }
            }
            Some((score, candidate))
        })
        .collect::<Vec<_>>();
    matches.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));
    let Some((best_score, best)) = matches.first().copied() else {
        return Err(format!(
            "error[native_ir.overload_no_match]: `{source_name}/{}` has no overload matching `{}`",
            arguments.len(),
            argument_contract(arguments)
        ));
    };
    if matches.get(1).is_some_and(|next| next.0 == best_score) {
        return Err(format!(
            "error[native_ir.overload_ambiguous]: `{source_name}/{}` remains ambiguous for `{}`",
            arguments.len(),
            argument_contract(arguments)
        ));
    }
    Ok(best)
}

/// Collapses equal inferred branches and otherwise returns `Dynamic`.
fn common_type(types: &[Option<CoreType>]) -> CoreType {
    let mut known = types.iter().flatten();
    let Some(first) = known.next() else {
        return CoreType::Dynamic;
    };
    if known.all(|candidate| candidate == first) {
        first.clone()
    } else {
        CoreType::Dynamic
    }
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
