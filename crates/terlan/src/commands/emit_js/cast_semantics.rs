use std::collections::HashMap;

use crate::compiler::native_ir::pattern_bound_names;
use crate::terlan_typeck::{
    CoreExpr, CoreLetBinding, CoreMapTypeField, CorePattern, CoreTupleTypeElem, CoreType,
};

/// Returns whether a CoreIR cast can lower as a JavaScript identity expression.
///
/// Inputs:
/// - `expr`: CoreIR source expression being cast.
/// - `target_type`: Checked result type from a cast or a control-flow join.
///
/// Output:
/// - `true` when the JS backend can prove the source already has the target
///   shape and no runtime conversion call is required.
/// - `false` when a concrete target lacks source type evidence or the cast
///   would require an explicit conversion implementation.
///
/// Transformation:
/// - Infers only obvious source types from CoreIR literals and typed CoreIR
///   nodes, then applies the small assignment-compatibility relation that JS
///   emission may erase safely. This deliberately refuses trait-backed
///   conversions until they lower as explicit conversion calls.
pub(super) fn cast_can_lower_as_js_identity(expr: &CoreExpr, target_type: &CoreType) -> bool {
    // Checked joins can widen to an open value even when their arms have
    // different representations. JavaScript already stores the value as is.
    // This applies only to the whole result. It cannot prove a narrower
    // target, a container element type or a function parameter contract.
    if matches!(target_type, CoreType::Dynamic | CoreType::Term) {
        return true;
    }
    if let (CoreExpr::Binary(raw), Some(expected)) = (expr, target_type.js_string_literal()) {
        return serde_json::from_str::<String>(raw).is_ok_and(|value| value == expected);
    }
    if matches!(expr, CoreExpr::Map(_)) && is_js_object(target_type) {
        return true;
    }
    // Contextual generic specialization annotates [] with its checked element
    // type. There are no values to convert; this is not a widening of an
    // arbitrary List[Dynamic] value or a cast to a target-specific wrapper.
    if matches!(expr, CoreExpr::List(items) | CoreExpr::Array(items) if items.is_empty())
        && matches!(target_type, CoreType::List(_))
    {
        return true;
    }
    inferred_core_expr_type(expr)
        .as_ref()
        .is_some_and(|source_type| core_type_is_js_identity_assignable(source_type, target_type))
}

/// Infers the obvious CoreIR type of an expression for JS cast classification.
///
/// Inputs:
/// - `expr`: CoreIR expression selected by the JS backend.
///
/// Output:
/// - `Some(CoreType)` for literals and typed CoreIR boundaries whose source
///   type is explicit in the node.
/// - `None` when the source depends on lexical variables, overload resolution,
///   imports, or richer module context not carried by the current JS emitter.
///
/// Transformation:
/// - Reads type information already present in CoreIR without reaching back
///   into syntax, HIR, or typechecker internals.
fn inferred_core_expr_type(expr: &CoreExpr) -> Option<CoreType> {
    match expr {
        CoreExpr::Int(_) => Some(CoreType::Int),
        CoreExpr::Float(_) => Some(CoreType::Float),
        CoreExpr::Binary(_) => Some(CoreType::String),
        CoreExpr::Var(value) if value == "true" || value == "false" => Some(CoreType::Bool),
        CoreExpr::Atom(value) if value == "true" || value == "false" => Some(CoreType::Bool),
        CoreExpr::Atom(value) => Some(CoreType::AtomLiteral(value.clone())),
        CoreExpr::Tuple(items) => items
            .iter()
            .map(inferred_core_expr_type)
            .map(|item| item.map(CoreTupleTypeElem::Type))
            .collect::<Option<Vec<_>>>()
            .map(CoreType::Tuple),
        CoreExpr::List(items) | CoreExpr::Array(items) => {
            literal_list_type(items.iter().map(inferred_core_expr_type))
        }
        CoreExpr::Cast { target_type, .. } => Some(target_type.clone()),
        CoreExpr::Intrinsic(call) => Some(call.return_type.clone()),
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => Some(CoreType::Arrow {
            params: (0..params.len())
                .map(|index| {
                    parameter_types
                        .get(index)
                        .and_then(Option::as_ref)
                        .cloned()
                        .unwrap_or(CoreType::Dynamic)
                })
                .collect(),
            return_type: Box::new(inferred_core_expr_type(body).unwrap_or(CoreType::Dynamic)),
        }),
        _ => None,
    }
}

/// Infers the element union only when every literal list element has known type evidence.
fn literal_list_type(item_types: impl Iterator<Item = Option<CoreType>>) -> Option<CoreType> {
    let mut alternatives = Vec::new();
    for item_type in item_types {
        let item_type = item_type?;
        if !alternatives.contains(&item_type) {
            alternatives.push(item_type);
        }
    }
    let element = match alternatives.len() {
        0 => CoreType::Dynamic,
        1 => alternatives.pop().unwrap(),
        _ => CoreType::Union(alternatives),
    };
    Some(CoreType::List(Box::new(element)))
}

/// Checks whether a source type can be erased to a target type in JS output.
///
/// Inputs:
/// - `source_type`: obvious source type inferred from CoreIR.
/// - `target_type`: requested cast target type.
///
/// Output:
/// - `true` for exact type matches and safe primitive widenings.
/// - `false` for conversions, unknown dynamic views, and target-specific
///   wrappers that need explicit conversion lowering.
///
/// Transformation:
/// - Implements only the JS backend's identity-erasure relation, not the full
///   Terlan typechecker subtype relation.
fn core_type_is_js_identity_assignable(source_type: &CoreType, target_type: &CoreType) -> bool {
    if source_type == target_type
        || (is_unit(source_type) && is_unit(target_type))
        || (matches!(source_type, CoreType::Map(_)) && is_js_object(target_type))
    {
        return true;
    }
    match (source_type, target_type) {
        (source, CoreType::String) if source.js_string_literal().is_some() => true,
        (CoreType::String, CoreType::Named(name)) | (CoreType::Named(name), CoreType::String)
            if name == "std.js.String.JsString" =>
        {
            true
        }
        (_, CoreType::Term) => true,
        (
            CoreType::Named(source)
            | CoreType::Apply {
                constructor: source,
                ..
            },
            CoreType::Named(target),
        ) if is_js_unknown(target) => source.rsplit_once('.').is_some_and(|(module, name)| {
            crate::support::js_binding_registry::is_declared_object_type(
                &crate::terlan_hir::public_type_path(module, name),
            )
        }),
        (CoreType::Map(_), CoreType::Named(target)) if is_js_unknown(target) => true,
        (CoreType::Union(sources), target) => sources
            .iter()
            .all(|source| core_type_is_js_identity_assignable(source, target)),
        (source, CoreType::Union(targets)) => targets
            .iter()
            .any(|target| core_type_is_js_identity_assignable(source, target)),
        (CoreType::Tuple(sources), CoreType::Tuple(targets)) => {
            sources.len() == targets.len()
                && sources.iter().zip(targets).all(|(source, target)| {
                    core_type_is_js_identity_assignable(
                        tuple_element_type(source),
                        tuple_element_type(target),
                    )
                })
        }
        (CoreType::List(source), CoreType::List(target)) => {
            core_type_is_js_identity_assignable(source, target)
        }
        (
            CoreType::Arrow {
                params: source_params,
                return_type: source_result,
            },
            CoreType::Arrow {
                params: target_params,
                return_type: target_result,
            },
        ) => {
            source_params.len() == target_params.len()
                && source_params
                    .iter()
                    .zip(target_params)
                    .all(|(source, target)| core_type_is_js_identity_assignable(target, source))
                && core_type_is_js_identity_assignable(source_result, target_result)
        }
        (CoreType::Arrow { return_type, .. }, CoreType::Apply { constructor, args })
            if constructor == "std.js.Callable.VariadicFunction" =>
        {
            match args.as_slice() {
                [CoreType::Named(domain), result]
                    if matches!(
                        domain.as_str(),
                        "std.js.Callable.AnyArguments" | "std.js.Callable.NeverArguments"
                    ) =>
                {
                    core_type_is_js_identity_assignable(return_type, result)
                }
                _ => false,
            }
        }
        (CoreType::Map(sources), CoreType::Map(targets)) => targets.iter().all(|target| {
            target.operator == ":"
                && sources.iter().any(|source| {
                    source.key == target.key
                        && source.operator == ":"
                        && core_type_is_js_identity_assignable(&source.value, &target.value)
                })
        }),
        (CoreType::Int | CoreType::Float, CoreType::Number)
        | (CoreType::AtomLiteral(_), CoreType::Atom) => true,
        _ => false,
    }
}

fn is_js_object(ty: &CoreType) -> bool {
    matches!(ty, CoreType::Named(name) if name == "std.js.Object.Object")
}

fn is_js_unknown(name: &str) -> bool {
    matches!(name, "std.js.Unknown" | "std.js.Unknown.Unknown")
}

/// Returns the semantic type of a positional or named tuple element.
fn tuple_element_type(element: &CoreTupleTypeElem) -> &CoreType {
    match element {
        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
    }
}

#[cfg(test)]
#[path = "cast_semantics_test.rs"]
mod tests;

/// Uses linked signatures to erase identity casts and normalize Unit call results.
pub(super) fn prepare_linked_expressions(core: &mut crate::terlan_typeck::CoreModule) {
    let mut functions = LinkedFunctions::new();
    for function in &core.functions {
        if let Some(return_type) = &function.core_return_type {
            functions.entry(function.name.clone()).or_default().insert(
                function.arity,
                CoreType::Arrow {
                    params: function
                        .params
                        .iter()
                        .map(|param| param.core_ty.clone().unwrap_or(CoreType::Dynamic))
                        .collect(),
                    return_type: Box::new(return_type.clone()),
                },
            );
        }
    }
    for function in &mut core.functions {
        for clause in &mut function.clauses {
            let mut environment = HashMap::new();
            for (index, parameter) in function.params.iter().enumerate() {
                let Some(parameter_type) = &parameter.core_ty else {
                    continue;
                };
                if let Some(pattern) = clause.core_patterns.get(index).and_then(Option::as_ref) {
                    bind_pattern_type(pattern, parameter_type, &mut environment);
                } else {
                    environment.insert(parameter.name.clone(), parameter_type.clone());
                }
            }
            for summary in clause
                .guard
                .iter_mut()
                .chain(std::iter::once(&mut clause.body))
            {
                if let Some(expr) = &mut summary.core_expr {
                    prepare_expr(expr, &functions, &environment);
                }
            }
        }
    }
}

type LinkedFunctions = HashMap<String, HashMap<usize, CoreType>>;

/// Rewrites checked expressions while retaining the lexical types in scope.
fn prepare_expr(
    expr: &mut CoreExpr,
    functions: &LinkedFunctions,
    environment: &HashMap<String, CoreType>,
) -> Option<CoreType> {
    match expr {
        CoreExpr::Let { bindings, body } => {
            let mut nested = environment.clone();
            for binding in bindings {
                let value_type = prepare_expr(&mut binding.value, functions, &nested);
                bind_scoped_pattern(&binding.pattern, value_type.as_ref(), &mut nested);
            }
            prepare_expr(body, functions, &nested)
        }
        CoreExpr::Case { scrutinee, clauses } => {
            let scrutinee_type = prepare_expr(scrutinee, functions, environment);
            let branch_types = clauses
                .iter_mut()
                .map(|clause| {
                    let mut nested = environment.clone();
                    bind_scoped_pattern(&clause.pattern, scrutinee_type.as_ref(), &mut nested);
                    if let Some(guard) = &mut clause.guard {
                        prepare_expr(guard, functions, &nested);
                    }
                    prepare_expr(&mut clause.body, functions, &nested)
                })
                .collect::<Vec<_>>();
            common_type(&branch_types)
        }
        CoreExpr::If { clauses } => {
            let branch_types = clauses
                .iter_mut()
                .map(|clause| {
                    prepare_expr(&mut clause.condition, functions, environment);
                    prepare_expr(&mut clause.body, functions, environment)
                })
                .collect::<Vec<_>>();
            common_type(&branch_types)
        }
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => {
            let mut nested = environment.clone();
            for (index, pattern) in params.iter().enumerate() {
                bind_scoped_pattern(
                    pattern,
                    parameter_types.get(index).and_then(Option::as_ref),
                    &mut nested,
                );
            }
            let return_type = prepare_expr(body, functions, &nested)?;
            Some(CoreType::Arrow {
                params: parameter_types
                    .iter()
                    .map(|parameter| parameter.clone().unwrap_or(CoreType::Dynamic))
                    .collect(),
                return_type: Box::new(return_type),
            })
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            let mut nested = environment.clone();
            for generator in generators {
                let source_type = prepare_expr(&mut generator.source, functions, &nested);
                let item_type = match &source_type {
                    Some(CoreType::List(item_type)) => Some(item_type.as_ref()),
                    _ => None,
                };
                bind_scoped_pattern(&generator.pattern, item_type, &mut nested);
            }
            for guard in guards {
                prepare_expr(guard, functions, &nested);
            }
            prepare_expr(expr, functions, &nested)
                .map(|item_type| CoreType::List(Box::new(item_type)))
        }
        CoreExpr::FunctionCall { callee, args } => {
            let callee_type = prepare_expr(callee, functions, environment);
            for argument in args.iter_mut() {
                prepare_expr(argument, functions, environment);
            }
            let arity = args.len();
            prepare_callback_result(expr, callee_type?, arity)
        }
        CoreExpr::Call { function, args, .. } => {
            let callee_type = environment.get(function).cloned();
            for argument in args.iter_mut() {
                prepare_expr(argument, functions, environment);
            }
            let arity = args.len();
            if let Some(callee_type) = callee_type {
                prepare_callback_result(expr, callee_type, arity)
            } else {
                match functions.get(function)?.get(&arity)? {
                    CoreType::Arrow { return_type, .. } => Some(return_type.as_ref().clone()),
                    _ => None,
                }
            }
        }
        CoreExpr::Cast {
            expr: value,
            target_type,
        } => {
            let source_type = prepare_expr(value, functions, environment);
            let result = target_type.clone();
            if source_type
                .as_ref()
                .is_some_and(|source| core_type_is_js_identity_assignable(source, target_type))
            {
                *expr = *std::mem::replace(value, Box::new(CoreExpr::Int(0)));
                return source_type;
            }
            Some(result)
        }
        CoreExpr::Var(name) => environment
            .get(name)
            .cloned()
            .or_else(|| {
                let overloads = functions.get(name)?;
                if overloads.len() == 1 {
                    overloads.values().next().cloned()
                } else {
                    None
                }
            })
            .or_else(|| inferred_core_expr_type(expr)),
        CoreExpr::Tuple(items) => {
            let elements = items
                .iter_mut()
                .map(|item| prepare_expr(item, functions, environment).map(CoreTupleTypeElem::Type))
                .collect::<Vec<_>>();
            elements
                .into_iter()
                .collect::<Option<_>>()
                .map(CoreType::Tuple)
        }
        CoreExpr::List(items) | CoreExpr::Array(items) => {
            let types = items
                .iter_mut()
                .map(|item| prepare_expr(item, functions, environment))
                .collect::<Vec<_>>();
            literal_list_type(types.into_iter())
        }
        CoreExpr::Map(fields) => Some(CoreType::Map(
            fields
                .iter_mut()
                .map(|field| CoreMapTypeField {
                    key: field.key.clone(),
                    operator: ":".into(),
                    readonly: false,
                    value: prepare_expr(&mut field.value, functions, environment)
                        .unwrap_or(CoreType::Dynamic),
                })
                .collect(),
        )),
        CoreExpr::FieldAccess { base, field } | CoreExpr::RecordAccess { base, field, .. } => {
            match prepare_expr(base, functions, environment)? {
                CoreType::Map(fields) => fields
                    .into_iter()
                    .find(|entry| entry.key == *field && entry.operator == ":")
                    .map(|entry| entry.value),
                CoreType::Struct { fields, .. } => fields
                    .iter()
                    .find(|entry| entry.name == *field)
                    .map(|entry| entry.ty.clone()),
                _ => None,
            }
        }
        CoreExpr::Index { base, index } => {
            let base_type = prepare_expr(base, functions, environment);
            prepare_expr(index, functions, environment);
            match base_type {
                Some(CoreType::List(item)) => Some(*item),
                _ => None,
            }
        }
        _ => {
            crate::terlan_typeck::visit_core_expr_children_mut(expr, &mut |child| {
                prepare_expr(child, functions, environment);
            });
            inferred_core_expr_type(expr)
        }
    }
}

fn prepare_callback_result(
    expr: &mut CoreExpr,
    callee: CoreType,
    arity: usize,
) -> Option<CoreType> {
    let CoreType::Arrow {
        params,
        return_type,
    } = callee
    else {
        return None;
    };
    if params.len() != arity {
        return None;
    }
    if is_unit(&return_type) {
        // JavaScript void callbacks may return undefined or an ignored value.
        // Evaluate the call once and supply Terlan's singleton.
        let value = std::mem::replace(expr, CoreExpr::Int(0));
        *expr = CoreExpr::Let {
            bindings: vec![CoreLetBinding {
                pattern: CorePattern::Var("$js$discard".into()),
                value,
            }],
            body: Box::new(CoreExpr::Atom("unit".into())),
        };
    }
    Some(*return_type)
}

fn is_unit(ty: &CoreType) -> bool {
    match ty {
        CoreType::AtomLiteral(value) => value == "unit",
        CoreType::Named(name) => matches!(
            name.as_str(),
            "Unit" | "std.core.Unit" | "std.core.Unit.Unit"
        ),
        _ => false,
    }
}

fn bind_scoped_pattern(
    pattern: &CorePattern,
    ty: Option<&CoreType>,
    environment: &mut HashMap<String, CoreType>,
) {
    for name in pattern_bound_names(pattern) {
        environment.remove(&name);
    }
    if let Some(ty) = ty {
        bind_pattern_type(pattern, ty, environment);
    }
}

/// Binds lexical names to the checked structural type of their pattern.
fn bind_pattern_type(
    pattern: &CorePattern,
    ty: &CoreType,
    environment: &mut HashMap<String, CoreType>,
) {
    match pattern {
        CorePattern::Var(name) => {
            environment.insert(name.clone(), ty.clone());
        }
        CorePattern::Alias { alias, pattern } => {
            environment.insert(alias.clone(), ty.clone());
            bind_pattern_type(pattern, ty, environment);
        }
        CorePattern::Tuple(patterns) => {
            let elements = match (ty, patterns.first()) {
                (CoreType::Tuple(elements), _) => Some(elements.as_slice()),
                (CoreType::Union(arms), Some(CorePattern::Atom(tag))) => {
                    tagged_tuple_elements(arms, tag, patterns.len())
                }
                _ => None,
            };
            if let Some(elements) = elements {
                for (pattern, element) in patterns.iter().zip(elements) {
                    bind_pattern_type(pattern, tuple_element_type(element), environment);
                }
            }
        }
        CorePattern::List(patterns) => {
            if let CoreType::List(item_type) = ty {
                for pattern in patterns {
                    bind_pattern_type(pattern, item_type, environment);
                }
            }
        }
        CorePattern::ListCons { head, tail } => {
            if let CoreType::List(item_type) = ty {
                bind_pattern_type(head, item_type, environment);
                bind_pattern_type(tail, ty, environment);
            }
        }
        CorePattern::Constructor { name, args, .. } => {
            if let (Some(payload), Some(payload_type)) =
                (args.first(), constructor_pattern_payload(ty, name))
            {
                bind_pattern_type(payload, payload_type, environment);
            }
        }
        _ => {}
    }
}

fn tagged_tuple_elements<'a>(
    arms: &'a [CoreType],
    tag: &str,
    arity: usize,
) -> Option<&'a [CoreTupleTypeElem]> {
    let mut matches = arms.iter().filter_map(|arm| {
        let CoreType::Tuple(elements) = arm else {
            return None;
        };
        (elements.len() == arity
            && matches!(elements.first().map(tuple_element_type), Some(CoreType::AtomLiteral(value)) if value == tag))
            .then_some(elements.as_slice())
    });
    let elements = matches.next()?;
    matches.next().is_none().then_some(elements)
}

fn constructor_pattern_payload<'a>(ty: &'a CoreType, name: &str) -> Option<&'a CoreType> {
    let constructor = name.rsplit('.').next()?;
    match ty {
        CoreType::Apply {
            constructor: applied,
            args,
        } if applied.rsplit('.').next() == Some("Result") && args.len() == 2 => match constructor {
            "Ok" => args.first(),
            "Err" => args.get(1),
            _ => None,
        },
        CoreType::Apply {
            constructor: applied,
            args,
        } if applied.rsplit('.').next() == Some("Option") && args.len() == 1 => {
            (constructor == "Some").then(|| &args[0])
        }
        CoreType::Union(arms) => {
            let tag = match constructor {
                "Some" => "some",
                "Ok" => "ok",
                "Err" => "error",
                _ => return None,
            };
            tagged_tuple_elements(arms, tag, 2)?
                .get(1)
                .map(tuple_element_type)
        }
        _ => None,
    }
}

fn common_type(types: &[Option<CoreType>]) -> Option<CoreType> {
    let first = types.first()?.as_ref()?;
    types
        .iter()
        .all(|ty| ty.as_ref() == Some(first))
        .then(|| first.clone())
}
