//! Lifts nested lambda arguments into owned-closure factory functions.

use std::collections::HashMap;

use super::VariableTypes;

use crate::terlan_typeck::{
    CoreExpr, CoreFunction, CoreModule, CoreParam, CorePattern, CoreProofCoverage, CoreType,
};

mod bindings;

type DeclaredTypes = HashMap<String, (Vec<String>, CoreType)>;
type Signatures = HashMap<(String, usize), (Vec<CoreType>, CoreType)>;

#[cfg(test)]
#[path = "nested_closure_lifting_test.rs"]
mod tests;

/// Stable source owner and callable signatures used while lifting closures.
#[derive(Clone, Copy)]
struct ClosureLiftEnvironment<'a> {
    signatures: &'a Signatures,
    arities: &'a HashMap<String, Option<usize>>,
    types: &'a DeclaredTypes,
    module: &'a str,
    owner: &'a CoreFunction,
}

pub(super) fn lift_nested_closure_arguments(cores: &mut [CoreModule]) -> Result<(), String> {
    let types = cores
        .iter()
        .flat_map(|core| {
            core.types.iter().filter_map(|ty| {
                ty.core_body.clone().map(|body| {
                    (
                        format!("{}.{}", core.module, ty.name),
                        (ty.params.clone(), body),
                    )
                })
            })
        })
        .collect::<HashMap<_, _>>();
    let mut signatures = Signatures::new();
    let mut arities = HashMap::new();
    for core in cores.iter() {
        for function in &core.functions {
            let name = format!("{}.{}", core.module, function.name);
            arities
                .entry(name.clone())
                .and_modify(|arity| *arity = None)
                .or_insert(Some(function.arity));
            if let Some(CoreType::Arrow {
                params,
                return_type,
            }) = super::generic_specialization::concrete_callable_signature(function)
            {
                signatures.insert((name, function.arity), (params, *return_type));
            }
        }
    }
    for core in cores.iter() {
        for function in &core.functions {
            if function.name.starts_with("$aot_comprehension_")
                && !signatures
                    .contains_key(&(format!("{}.{}", core.module, function.name), function.arity))
            {
                return Err(format!(
                    "error[native_ir.closure_signature]: generated helper `{}.{}/{}` lost its closed signature (parameters={}, result={})",
                    core.module,
                    function.name,
                    function.arity,
                    function.params.iter().all(|param| param.core_ty.is_some()),
                    function.core_return_type.is_some()
                ));
            }
        }
    }

    for core in cores {
        let module = core.module.clone();
        let mut cursor = 0;
        let mut ordinal = 0_u64;
        while cursor < core.functions.len() {
            let owner = core.functions[cursor].clone();
            let mut generated = Vec::new();
            let mut variables = owner
                .params
                .iter()
                .filter_map(|param| param.core_ty.clone().map(|ty| (param.name.clone(), ty)))
                .collect::<HashMap<_, _>>();
            for clause in &owner.clauses {
                for pattern in clause.core_patterns.iter().flatten() {
                    if let CorePattern::Var(name) = pattern {
                        if let Some(ty) = owner
                            .params
                            .iter()
                            .find(|param| param.name == *name)
                            .and_then(|param| param.core_ty.clone())
                        {
                            variables.insert(name.clone(), ty);
                        }
                    }
                }
            }
            for clause in &mut core.functions[cursor].clauses {
                if let Some(body) = clause.body.core_expr.as_mut() {
                    // Whole-result references already use the ordinary closure
                    // lowerer; lifting a generated factory's result again would
                    // manufacture an unbounded chain of identical factories.
                    if matches!(owner.core_return_type, Some(CoreType::Arrow { .. }))
                        && named_function_reference(body, &variables)
                    {
                        continue;
                    }
                    if let (
                        CoreExpr::Lam { params, body, .. },
                        Some(CoreType::Arrow {
                            params: parameter_types,
                            return_type,
                        }),
                    ) = (&mut *body, owner.core_return_type.as_ref())
                    {
                        let mut lambda_variables = variables.clone();
                        for (pattern, ty) in params.iter().zip(parameter_types) {
                            if let CorePattern::Var(name) = pattern {
                                lambda_variables.insert(name.clone(), ty.clone());
                            }
                        }
                        // An escaping lambda has no separate function-result
                        // annotation pass. Preserve its checked record layout
                        // when it constructs the result directly.
                        if matches!(
                            (&**body, &**return_type),
                            (CoreExpr::Map(_), CoreType::Map(_))
                        ) {
                            let record =
                                std::mem::replace(body.as_mut(), CoreExpr::Map(Vec::new()));
                            **body = CoreExpr::Cast {
                                expr: Box::new(record),
                                target_type: (**return_type).clone(),
                            };
                        }
                        rewrite(
                            body,
                            Some(return_type),
                            &lambda_variables,
                            ClosureLiftEnvironment {
                                signatures: &signatures,
                                arities: &arities,
                                types: &types,
                                module: &module,
                                owner: &owner,
                            },
                            &mut generated,
                            &mut ordinal,
                        )?;
                    } else {
                        rewrite(
                            body,
                            owner.core_return_type.as_ref(),
                            &variables,
                            ClosureLiftEnvironment {
                                signatures: &signatures,
                                arities: &arities,
                                types: &types,
                                module: &module,
                                owner: &owner,
                            },
                            &mut generated,
                            &mut ordinal,
                        )?;
                    }
                }
            }
            core.functions.extend(generated);
            cursor += 1;
        }
    }
    Ok(())
}
fn rewrite(
    expr: &mut CoreExpr,
    expected: Option<&CoreType>,
    variables: &VariableTypes,
    environment: ClosureLiftEnvironment<'_>,
    generated: &mut Vec<CoreFunction>,
    ordinal: &mut u64,
) -> Result<(), String> {
    let ClosureLiftEnvironment {
        signatures,
        types,
        module,
        owner,
        ..
    } = environment;
    if let CoreExpr::Call { function, args, .. } = expr {
        if matches!(variables.get(function), Some(CoreType::Arrow { .. })) {
            *expr = CoreExpr::FunctionCall {
                callee: Box::new(CoreExpr::Var(function.clone())),
                args: std::mem::take(args),
            };
        }
    }
    if (matches!(expr, CoreExpr::Lam { .. }) || named_function_reference(expr, variables))
        && matches!(expected, Some(CoreType::Arrow { .. }))
    {
        let lambda = expr.clone();
        let mut captures = super::free_variables(&lambda)
            .into_iter()
            .filter(|name| variables.contains_key(name))
            .collect::<Vec<_>>();
        captures.sort();
        captures.dedup();
        let name = format!("$aot_closure_factory_{}_{}", owner.name, *ordinal);
        *ordinal = ordinal.saturating_add(1);
        let factory = closure_factory(
            owner,
            name.clone(),
            &captures,
            variables,
            expected.expect("callable expected type"),
            lambda,
        )?;
        generated.push(factory);
        *expr = CoreExpr::Call {
            type_args: Vec::new(),
            function: name,
            args: captures.into_iter().map(CoreExpr::Var).collect(),
        };
        return Ok(());
    }

    match expr {
        CoreExpr::Call { function, args, .. } => {
            let expected = signature(signatures, module, function, args.len())
                .map(|signature| signature.0.clone());
            if args
                .iter()
                .any(|argument| matches!(argument, CoreExpr::Lam { .. }))
                && expected.is_none()
            {
                return Err(format!(
                    "error[native_ir.closure_signature]: `{function}/{}` has a direct lambda argument but no concrete callable signature",
                    args.len()
                ));
            }
            for (index, arg) in args.iter_mut().enumerate() {
                if matches!(arg, CoreExpr::Lam { .. })
                    && !matches!(
                        expected.as_ref().and_then(|types| types.get(index)),
                        Some(CoreType::Arrow { .. })
                    )
                {
                    return Err(format!(
                        "error[native_ir.closure_signature]: argument {} of `{function}/{}` is a lambda without an arrow contract",
                        index + 1,
                        args.len()
                    ));
                }
                rewrite(
                    arg,
                    expected.as_ref().and_then(|types| types.get(index)),
                    variables,
                    environment,
                    generated,
                    ordinal,
                )?;
            }
        }
        CoreExpr::Let { bindings, body } => {
            let variables =
                bindings::lift(bindings, body, variables, environment, generated, ordinal)?;
            rewrite(body, expected, &variables, environment, generated, ordinal)?;
        }
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => {
            let mut variables = super::generic_specialization::lambda_type_scope(
                params,
                parameter_types,
                variables,
            );
            if let Some(CoreType::Arrow {
                params: parameter_types,
                ..
            }) = expected
            {
                for (pattern, ty) in params.iter().zip(parameter_types) {
                    bind_pattern_variables(pattern, ty, &mut variables);
                }
            }
            rewrite(body, None, &variables, environment, generated, ordinal)?;
        }
        CoreExpr::Tuple(items) => {
            let types = expected.and_then(|ty| {
                super::collection_intrinsic_specialization::contextual_tuple_elements(items, ty)
            });
            for (index, item) in items.iter_mut().enumerate() {
                rewrite(
                    item,
                    types.as_ref().and_then(|types| types.get(index).copied()),
                    variables,
                    environment,
                    generated,
                    ordinal,
                )?;
            }
        }
        CoreExpr::List(items) | CoreExpr::Array(items) => {
            let element =
                expected.and_then(super::collection_intrinsic_specialization::indexed_element);
            for item in items {
                rewrite(item, element, variables, environment, generated, ordinal)?;
            }
        }
        CoreExpr::ListCons { head, tail } => {
            let element =
                expected.and_then(super::collection_intrinsic_specialization::list_element);
            rewrite(head, element, variables, environment, generated, ordinal)?;
            rewrite(tail, expected, variables, environment, generated, ordinal)?;
        }
        CoreExpr::Index {
            base: head,
            index: tail,
        }
        | CoreExpr::BinaryOp {
            left: head,
            right: tail,
            ..
        } => {
            rewrite(head, None, variables, environment, generated, ordinal)?;
            rewrite(tail, None, variables, environment, generated, ordinal)?;
        }
        CoreExpr::Intrinsic(call) => {
            let expected = matches!(
                call.id,
                crate::terlan_typeck::CoreIntrinsicId::Primitive(
                    crate::terlan_typeck::CorePrimitiveIntrinsic::ListNew
                        | crate::terlan_typeck::CorePrimitiveIntrinsic::ListConcat
                )
            )
            .then_some(&call.return_type);
            for (index, arg) in call.args.iter_mut().enumerate() {
                if index == 0
                    && super::reflection::is_reflection(&call.id)
                    && super::reflection::referenced_signature(arg).is_some()
                {
                    continue;
                }
                rewrite(arg, expected, variables, environment, generated, ordinal)?;
            }
        }
        CoreExpr::ConstructorCall {
            constructor,
            constructor_identity,
            type_args,
            args,
        } => {
            // Named constructor fields have already been ordered by the
            // checker. Preserve each field's contract for closure lifting,
            // including constructors nested in another argument.
            let identity = constructor_identity.as_deref().unwrap_or(constructor);
            let declared = constructor_record(identity, type_args, environment.types, module);
            let parameters = match declared.as_ref().or(expected) {
                Some(CoreType::Struct { name, fields })
                    if fields.len() == args.len()
                        && (name == identity || name == &format!("{module}.{identity}")) =>
                {
                    Some(fields.iter().map(|field| &field.ty).collect::<Vec<_>>())
                }
                // A variant stores the same fields that its pattern binds.
                // Keep the checked payload types through nested constructors.
                Some(ty) if !args.is_empty() => {
                    super::generic_specialization::constructor_argument_types(ty, identity)
                        .filter(|types| types.len() == args.len())
                }
                _ => None,
            };
            for (index, arg) in args.iter_mut().enumerate() {
                rewrite(
                    arg,
                    parameters.as_ref().map(|types| types[index]),
                    variables,
                    environment,
                    generated,
                    ordinal,
                )?;
            }
        }
        CoreExpr::RemoteCall { args, .. } => {
            for arg in args {
                rewrite(arg, None, variables, environment, generated, ordinal)?;
            }
        }
        CoreExpr::FunctionCall { callee, args } => {
            let parameters = match infer_projected(callee, variables, environment) {
                Some(CoreType::Arrow { params, .. }) => Some(params),
                _ => None,
            };
            rewrite(callee, None, variables, environment, generated, ordinal)?;
            for (index, arg) in args.iter_mut().enumerate() {
                rewrite(
                    arg,
                    parameters
                        .as_ref()
                        .and_then(|parameters| parameters.get(index)),
                    variables,
                    environment,
                    generated,
                    ordinal,
                )?;
            }
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            rewrite(receiver, None, variables, environment, generated, ordinal)?;
            for arg in args {
                rewrite(arg, None, variables, environment, generated, ordinal)?;
            }
        }
        CoreExpr::Map(fields) => {
            // Structural fields may be reordered. Select each contract by
            // its checked key, including callbacks inside lists and unions.
            for field in fields {
                let field_type = expected.and_then(|ty| {
                    super::collection_intrinsic_specialization::named_field_type(ty, &field.key)
                });
                rewrite(
                    &mut field.value,
                    field_type,
                    variables,
                    environment,
                    generated,
                    ordinal,
                )?;
            }
        }
        CoreExpr::RecordConstruct { name, fields }
        | CoreExpr::TemplateInstantiate { name, fields } => {
            let record_type = match expected {
                Some(ty @ CoreType::Struct { .. }) => Some(ty.clone()),
                Some(CoreType::Apply { constructor, args }) => types
                    .get(constructor)
                    .or_else(|| types.get(&format!("{module}.{constructor}")))
                    .filter(|(parameters, _)| parameters.len() == args.len())
                    .map(|(parameters, body)| {
                        let values = parameters
                            .iter()
                            .cloned()
                            .zip(args.iter().cloned())
                            .collect();
                        super::generic_specialization::substitute(body, parameters, &values)
                    }),
                _ => types
                    .get(name)
                    .or_else(|| types.get(&format!("{module}.{name}")))
                    .filter(|(parameters, _)| parameters.is_empty())
                    .map(|(_, body)| body.clone()),
            };
            for field in fields {
                rewrite(
                    &mut field.value,
                    record_type.as_ref().and_then(|ty| {
                        super::collection_intrinsic_specialization::named_field_type(ty, &field.key)
                    }),
                    variables,
                    environment,
                    generated,
                    ordinal,
                )?;
            }
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            rewrite(base, None, variables, environment, generated, ordinal)?;
            for field in fields {
                rewrite(
                    &mut field.value,
                    None,
                    variables,
                    environment,
                    generated,
                    ordinal,
                )?;
            }
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::UnaryOp { operand: base, .. } => {
            rewrite(base, None, variables, environment, generated, ordinal)?
        }
        CoreExpr::Cast { expr, target_type } => rewrite(
            expr,
            Some(target_type),
            variables,
            environment,
            generated,
            ordinal,
        )?,
        CoreExpr::Case { scrutinee, clauses } => {
            let scrutinee_type = infer_projected(scrutinee, variables, environment);
            rewrite(scrutinee, None, variables, environment, generated, ordinal)?;
            for clause in clauses {
                let clause_variables =
                    branch_scope(variables, &clause.pattern, scrutinee_type.as_ref());
                if let Some(guard) = &mut clause.guard {
                    rewrite(
                        guard,
                        None,
                        &clause_variables,
                        environment,
                        generated,
                        ordinal,
                    )?;
                }
                rewrite(
                    &mut clause.body,
                    expected,
                    &clause_variables,
                    environment,
                    generated,
                    ordinal,
                )?;
            }
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                rewrite(
                    &mut clause.condition,
                    None,
                    variables,
                    environment,
                    generated,
                    ordinal,
                )?;
                rewrite(
                    &mut clause.body,
                    expected,
                    variables,
                    environment,
                    generated,
                    ordinal,
                )?;
            }
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            for arg in args {
                rewrite(arg, None, variables, environment, generated, ordinal)?;
            }
            rewrite(record, None, variables, environment, generated, ordinal)?;
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            rewrite(expr, None, variables, environment, generated, ordinal)?;
            for generator in generators {
                rewrite(
                    &mut generator.source,
                    None,
                    variables,
                    environment,
                    generated,
                    ordinal,
                )?;
            }
            for guard in guards {
                rewrite(guard, None, variables, environment, generated, ordinal)?;
            }
        }
        CoreExpr::Try { .. } | CoreExpr::SqlQuery { .. } => {}
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
    Ok(())
}

fn constructor_record(
    name: &str,
    args: &[CoreType],
    declarations: &DeclaredTypes,
    module: &str,
) -> Option<CoreType> {
    let (parameters, body) = declarations
        .get(name)
        .or_else(|| declarations.get(&format!("{}.{name}", module)))?;
    if !matches!(body, CoreType::Struct { .. }) || parameters.len() != args.len() {
        return None;
    }
    if args.is_empty() {
        return Some(body.clone());
    }
    let values = parameters
        .iter()
        .cloned()
        .zip(args.iter().cloned())
        .collect();
    Some(super::generic_specialization::substitute(
        body, parameters, &values,
    ))
}

/// Recovers callback signatures from concrete generic record projections.
fn infer_projected(
    expr: &CoreExpr,
    variables: &VariableTypes,
    environment: ClosureLiftEnvironment<'_>,
) -> Option<CoreType> {
    infer(
        expr,
        variables,
        environment.signatures,
        environment.types,
        environment.module,
    )
}

fn branch_scope(
    variables: &VariableTypes,
    pattern: &CorePattern,
    scrutinee: Option<&CoreType>,
) -> VariableTypes {
    let mut scope = variables.clone();
    for name in super::expression::free_variable_analysis::pattern_bound_names(pattern) {
        scope.remove(&name);
    }
    if let Some(ty) = scrutinee {
        bind_pattern_variables(pattern, ty, &mut scope);
    }
    scope
}

fn named_function_reference(expr: &CoreExpr, variables: &VariableTypes) -> bool {
    match expr {
        CoreExpr::Var(name) => !variables.contains_key(name),
        CoreExpr::RemoteFunRef { .. } => true,
        _ => false,
    }
}

fn bind_pattern_variables(pattern: &CorePattern, ty: &CoreType, variables: &mut VariableTypes) {
    super::generic_specialization::bind_pattern_types(pattern, ty, variables);
}

fn closure_factory(
    owner: &CoreFunction,
    name: String,
    captures: &[String],
    variables: &VariableTypes,
    return_type: &CoreType,
    lambda: CoreExpr,
) -> Result<CoreFunction, String> {
    let mut factory = owner.clone();
    factory.name = name;
    factory.public = false;
    factory.generic_params.clear();
    factory.native_operation = None;
    factory.clear_method_dispatch();
    factory.params = captures
        .iter()
        .map(|name| {
            let ty = variables.get(name).cloned().ok_or_else(|| {
                format!("error[native_ir.closure_capture_type]: `{name}` has no concrete type")
            })?;
            Ok(CoreParam {
                name: name.clone(),
                ty: ty.contract_text(),
                core_ty: Some(ty),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    factory.arity = factory.params.len();
    factory.return_type = return_type.contract_text();
    factory.core_return_type = Some(return_type.clone());
    factory.clauses.truncate(1);
    let clause = factory
        .clauses
        .first_mut()
        .ok_or_else(|| "error[native_ir.closure_factory]: owner has no clause".to_string())?;
    clause.patterns = captures.to_vec();
    clause.core_patterns = captures
        .iter()
        .cloned()
        .map(CorePattern::Var)
        .map(Some)
        .collect();
    clause.pattern_proof_coverage = vec![CoreProofCoverage::RuntimeBoundary; captures.len()];
    clause.pattern_checked_preservation_evidence = vec![None; captures.len()];
    clause.guard = None;
    clause.body.core_expr = Some(lambda);
    clause.body.proof_coverage = CoreProofCoverage::RuntimeBoundary;
    clause.body.checked_preservation_evidence = None;
    Ok(factory)
}

fn signature<'a>(
    signatures: &'a Signatures,
    module: &str,
    function: &str,
    arity: usize,
) -> Option<&'a (Vec<CoreType>, CoreType)> {
    signatures
        .get(&(function.to_string(), arity))
        .or_else(|| signatures.get(&(format!("{module}.{function}"), arity)))
        .or_else(|| {
            let mut matches = signatures
                .iter()
                .filter_map(|((name, candidate_arity), value)| {
                    (*candidate_arity == arity
                        && name.rsplit('.').next() == function.rsplit('.').next())
                    .then_some(value)
                });
            let first = matches.next()?;
            matches.all(|candidate| candidate == first).then_some(first)
        })
}

/// Retain declaration lookup through nested expressions. A case may
/// destructure a projected generic field before a lambda captures its result.
fn infer(
    expr: &CoreExpr,
    variables: &VariableTypes,
    signatures: &Signatures,
    declarations: &DeclaredTypes,
    module: &str,
) -> Option<CoreType> {
    use super::structured_case::{product_type, ControlResult};
    let product = || {
        product_type(expr, |value| {
            infer(value, variables, signatures, declarations, module)
        })
    };
    match expr {
        CoreExpr::ConstructorCall {
            constructor,
            constructor_identity,
            type_args,
            ..
        } => constructor_record(
            constructor_identity.as_deref().unwrap_or(constructor),
            type_args,
            declarations,
            module,
        )
        .or_else(product),
        // Inlining a private factory can expose its record literal where
        // the call used to supply a return type. Keep the declared layout
        // so a later closure can capture a projected callback.
        CoreExpr::RecordConstruct { name, fields }
        | CoreExpr::TemplateInstantiate { name, fields } => {
            let (params, body) = declarations
                .get(name)
                .or_else(|| declarations.get(&format!("{module}.{name}")))?;
            let CoreType::Struct {
                fields: declared, ..
            } = body
            else {
                return None;
            };
            if params.is_empty() {
                return Some(body.clone());
            }
            // A branch-local initializer has no call result to supply the
            // owner's arguments. Infer the same nominal application as a
            // receiver or generic call, using the branch's lexical bindings.
            super::generic_specialization::infer_record_application(
                name,
                params,
                declared
                    .iter()
                    .map(|field| (field.name.as_str(), Some(&field.ty))),
                fields,
                |value| infer(value, variables, signatures, declarations, module),
            )
        }
        CoreExpr::FieldAccess { base, field } | CoreExpr::RecordAccess { base, field, .. } => {
            let base = infer(base, variables, signatures, declarations, module)?;
            let base = match base {
                CoreType::Apply { constructor, args } => {
                    let (parameters, body) = declarations
                        .get(&constructor)
                        .or_else(|| declarations.get(&format!("{}.{constructor}", module)))?;
                    if parameters.len() != args.len() {
                        return None;
                    }
                    let values = parameters.iter().cloned().zip(args).collect();
                    super::generic_specialization::substitute(body, parameters, &values)
                }
                CoreType::Named(name) => declarations
                    .get(&name)
                    .or_else(|| declarations.get(&format!("{}.{name}", module)))?
                    .1
                    .clone(),
                ty => ty,
            };
            super::collection_intrinsic_specialization::named_field_type(&base, field).cloned()
        }
        CoreExpr::Int(_) => Some(CoreType::Int),
        CoreExpr::Float(_) => Some(CoreType::Float),
        CoreExpr::Binary(_) => Some(CoreType::String),
        CoreExpr::Atom(value) => Some(CoreType::builtin_atom(value).unwrap_or(CoreType::Atom)),
        CoreExpr::Var(name) => variables
            .get(name)
            .cloned()
            .or_else(|| CoreType::implicit_value(name)),
        CoreExpr::RemoteFunRef {
            module,
            function,
            arity,
        } => {
            let (params, result) = signatures.get(&(format!("{module}.{function}"), *arity))?;
            Some(CoreType::Arrow {
                params: params.clone(),
                return_type: Box::new(result.clone()),
            })
        }
        CoreExpr::Intrinsic(call) => Some(call.return_type.clone()),
        CoreExpr::Call { function, args, .. } => {
            signature(signatures, module, function, args.len()).map(|signature| signature.1.clone())
        }
        CoreExpr::Cast { target_type, .. } => Some(target_type.clone()),
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => {
            let locals = super::generic_specialization::lambda_type_scope(
                params,
                parameter_types,
                variables,
            );
            super::generic_specialization::lambda_signature(
                params,
                parameter_types,
                infer(body, &locals, signatures, declarations, module),
            )
        }
        CoreExpr::Case { scrutinee, clauses } => {
            let scrutinee_type = infer(scrutinee, variables, signatures, declarations, module);
            let mut result = ControlResult::default();
            for clause in clauses {
                result.include(&clause.body, || {
                    let scope = branch_scope(variables, &clause.pattern, scrutinee_type.as_ref());
                    infer(&clause.body, &scope, signatures, declarations, module)
                })?;
            }
            result.finish()
        }
        CoreExpr::If { clauses } => {
            let mut result = ControlResult::default();
            for clause in clauses {
                result.include(&clause.body, || {
                    infer(&clause.body, variables, signatures, declarations, module)
                })?;
            }
            result.finish()
        }
        CoreExpr::FunctionCall { callee, args } => {
            let ty = infer(callee, variables, signatures, declarations, module)?;
            super::standard_abi::invocation_result(&ty, args.len())
        }
        CoreExpr::Let { bindings, body } => {
            let mut variables = variables.clone();
            for binding in bindings {
                let ty = infer(&binding.value, &variables, signatures, declarations, module)?;
                bind_pattern_variables(&binding.pattern, &ty, &mut variables);
            }
            infer(body, &variables, signatures, declarations, module)
        }
        CoreExpr::Map(fields) => super::aggregate_types::infer_record_literal(fields, |value| {
            infer(value, variables, signatures, declarations, module)
        }),
        CoreExpr::List(items) if !items.is_empty() => {
            infer(&items[0], variables, signatures, declarations, module)
                .map(|ty| CoreType::List(Box::new(ty)))
        }
        CoreExpr::Tuple(_) => product(),
        CoreExpr::UnaryOp { operand, .. } => {
            infer(operand, variables, signatures, declarations, module)
        }
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => super::expression::infer_core_binary_type(
            operator,
            infer(left, variables, signatures, declarations, module),
            infer(right, variables, signatures, declarations, module),
        ),
        _ => None,
    }
}
