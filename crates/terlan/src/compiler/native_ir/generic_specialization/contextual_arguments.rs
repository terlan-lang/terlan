use super::{contains_generic_parameter, infer_type, substitute, CallableTemplates};
use crate::terlan_typeck::{CoreExpr, CoreTupleTypeElem, CoreType};
use std::collections::HashMap;

use super::super::expression::needs_contextual_type;

pub(super) fn contextual_literal_type(
    argument: &CoreExpr,
    expected: &CoreType,
) -> Option<CoreType> {
    match (argument, expected) {
        // A checked None can reach specialization as a bare atom. It has
        // no payload from which to reconstruct its enclosing Option.
        (CoreExpr::Atom(tag), CoreType::Apply { constructor, args })
            if tag == "none"
                && args.len() == 1
                && matches!(
                    constructor.as_str(),
                    "Option" | "std.core.Option" | "std.core.Option.Option"
                ) =>
        {
            Some(expected.clone())
        }
        (CoreExpr::Binary(_), CoreType::Binary | CoreType::String) => Some(expected.clone()),
        (CoreExpr::Binary(text), _) => {
            let literal = expected.js_string_literal()?;
            serde_json::from_str::<String>(text)
                .is_ok_and(|value| value == literal)
                .then(|| expected.clone())
        }
        _ => None,
    }
}

fn binding_string_literal_type(expected: &CoreType, literal: &str) -> Option<CoreType> {
    if expected.js_string_literal() == Some(literal) {
        return Some(expected.clone());
    }
    match expected {
        CoreType::Union(arms) => arms
            .iter()
            .find_map(|arm| binding_string_literal_type(arm, literal)),
        CoreType::Named(name) => {
            let (owner, leaf) = name.rsplit_once('.')?;
            let module = crate::terlan_hir::public_type_path(owner, leaf);
            crate::support::js_binding_registry::contains_string_literal(&module, literal)
                .then(|| expected.clone())
        }
        _ => None,
    }
}

pub(super) fn contextual_binding_literal_type(
    argument: &CoreExpr,
    expected: &CoreType,
) -> Option<CoreType> {
    let CoreExpr::Binary(text) = argument else {
        return None;
    };
    let literal = serde_json::from_str::<String>(text).ok()?;
    binding_string_literal_type(expected, &literal)
}

fn contextualize_nested_exact_strings(argument: &mut CoreExpr, expected: &CoreType) {
    match (argument, expected) {
        (CoreExpr::Map(values), CoreType::Map(fields)) => {
            for value in values {
                if let Some(field) = fields.iter().find(|field| field.key == value.key) {
                    contextualize_exact_strings(&mut value.value, &field.value);
                }
            }
        }
        (CoreExpr::Tuple(values), CoreType::Tuple(items)) => {
            for (value, item) in values.iter_mut().zip(items) {
                let expected = match item {
                    CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                };
                contextualize_exact_strings(value, expected);
            }
        }
        _ => {}
    }
}

fn contextualize_exact_strings(argument: &mut CoreExpr, expected: &CoreType) {
    if expected.js_string_literal().is_some() {
        apply_contextual_argument_type(argument, expected);
    } else {
        contextualize_nested_exact_strings(argument, expected);
    }
}

pub(super) fn apply_contextual_argument_type(argument: &mut CoreExpr, expected: &CoreType) {
    if let CoreExpr::Cast { expr, target_type } = argument {
        contextualize_nested_exact_strings(expr, expected);
        if needs_contextual_type(expr) || contextual_literal_type(expr, expected).is_some() {
            *target_type = expected.clone();
        }
        return;
    }
    if let (
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        },
        CoreType::Arrow {
            params: expected_params,
            return_type,
        },
    ) = (&mut *argument, expected)
    {
        if params.len() == expected_params.len() {
            *parameter_types = expected_params.iter().cloned().map(Some).collect();
            apply_contextual_argument_type(body, return_type);
        }
        return;
    }
    contextualize_nested_exact_strings(argument, expected);
    if needs_contextual_type(argument)
        || contextual_literal_type(argument, expected).is_some()
        || (matches!(argument, CoreExpr::RecordConstruct { .. })
            && matches!(expected, CoreType::Apply { .. }))
    {
        let expression = std::mem::replace(argument, CoreExpr::Atom("Unit".to_string()));
        *argument = CoreExpr::Cast {
            expr: Box::new(expression),
            target_type: expected.clone(),
        };
    }
}

/// A JavaScript array literal uses the inferred const tuple shape at this call.
pub(super) fn materialize_const_literal_tuples(argument: &mut CoreExpr, expected: &CoreType) {
    if let CoreExpr::Cast { expr, .. } = argument {
        materialize_const_literal_tuples(expr, expected);
        return;
    }
    if matches!(expected, CoreType::Tuple(_)) {
        if let CoreExpr::List(items) | CoreExpr::Array(items) = argument {
            *argument = CoreExpr::Tuple(std::mem::take(items));
        }
    }
    match (argument, expected) {
        (CoreExpr::Tuple(items), CoreType::Tuple(elements)) => {
            for (item, element) in items.iter_mut().zip(elements) {
                if let CoreTupleTypeElem::Type(expected) = element {
                    materialize_const_literal_tuples(item, expected);
                }
            }
        }
        (CoreExpr::Map(values), CoreType::Map(fields)) => {
            for (value, field) in values.iter_mut().zip(fields) {
                materialize_const_literal_tuples(&mut value.value, &field.value);
            }
        }
        _ => {}
    }
}

/// A helper can return a checked tagged tuple even when the caller passes
/// it to a union parameter. Carry the receiving type across specialization
/// without changing the producer's representation or its other uses.
pub(super) fn apply_call_argument_type(
    argument: &mut CoreExpr,
    expected: &CoreType,
    infer: impl FnOnce(&CoreExpr) -> Option<CoreType>,
) {
    // An earlier or later argument can require shared storage for a
    // generic slot. Box the local scalar once at the value boundary.
    if super::super::dynamic_return::is_open_field(expected) {
        if infer(argument)
            .as_ref()
            .and_then(super::super::dynamic_return::shared_scalar_storage)
            .as_ref()
            == Some(expected)
        {
            let expr = Box::new(std::mem::replace(argument, CoreExpr::Atom("Unit".into())));
            *argument = CoreExpr::Cast {
                expr,
                target_type: expected.clone(),
            };
        } else {
            apply_contextual_argument_type(argument, expected);
        }
        return;
    }
    if matches!(argument, CoreExpr::Call { .. } | CoreExpr::Var(_))
        && matches!(expected, CoreType::Union(arms) if arms.iter().any(|arm| matches!(arm, CoreType::Tuple(_))))
    {
        if let Some(actual @ CoreType::Tuple(_)) = infer(argument) {
            if super::generic_unification::contextual_union_argument(
                expected.clone(),
                actual.clone(),
                &[],
            ) == *expected
            {
                let expr = Box::new(std::mem::replace(argument, CoreExpr::Atom("Unit".into())));
                // Preserve the exact source layout across call splitting.
                // The consumer's field names may differ or be absent.
                let expr = match expected {
                    CoreType::Union(arms) if !arms.contains(&actual) => Box::new(CoreExpr::Cast {
                        expr,
                        target_type: actual,
                    }),
                    _ => expr,
                };
                *argument = CoreExpr::Cast {
                    expr,
                    target_type: expected.clone(),
                };
                return;
            }
        }
    }
    apply_contextual_argument_type(argument, expected);
}

/// Supply the checked parameter types before a generic function reference
/// becomes a direct call. Static callable lowering runs after specialization
/// and cannot reconstruct those type arguments from an erased reference.
pub(super) fn resolve_named_callback(
    arg: &mut CoreExpr,
    index: usize,
    parameter_types: &[CoreType],
    variables: &std::collections::HashMap<String, CoreType>,
    templates: &super::CallableTemplates,
    module: &str,
    generic_caller: bool,
) {
    let function = match arg {
        CoreExpr::Var(name)
            if !variables.contains_key(name)
                && (generic_caller
                    || super::generic_template(templates, module, name, parameter_types.len())
                        .is_some()) =>
        {
            name.clone()
        }
        CoreExpr::RemoteFunRef {
            module: provider,
            function,
            arity,
        } if *arity == parameter_types.len() => {
            let name = format!("{provider}.{function}");
            if super::generic_template(templates, module, &name, *arity).is_none() {
                return;
            }
            name
        }
        _ => return,
    };
    *arg = named_callback(function, index, parameter_types);
}

/// A checked function reference can be elaborated as soon as all callback
/// inputs are established, before or during generic specialization.
pub(in crate::compiler::native_ir) fn named_callback(
    function: String,
    index: usize,
    parameter_types: &[CoreType],
) -> CoreExpr {
    let parameters = (0..parameter_types.len())
        .map(|parameter| format!("$native_named_callback_{index}_{parameter}"))
        .collect::<Vec<_>>();
    CoreExpr::Lam {
        parameter_types: parameter_types.iter().cloned().map(Some).collect(),
        params: parameters
            .iter()
            .cloned()
            .map(super::CorePattern::Var)
            .collect(),
        body: Box::new(CoreExpr::Call {
            type_args: Vec::new(),
            function,
            args: parameters.into_iter().map(CoreExpr::Var).collect(),
        }),
    }
}

/// A solved input may carry a more precise storage type than its source
/// annotation. Share it across callback ordering and contextual inference.
pub(in crate::compiler::native_ir) fn ready_callback<'a>(
    indices: impl Iterator<Item = usize>,
    parameter: impl Fn(usize) -> Option<&'a CoreType>,
    generics: &[String],
    bindings: &HashMap<String, CoreType>,
) -> Option<(usize, CoreType)> {
    indices.enumerate().find_map(|(slot, i)| {
        let arrow = super::super::standard_abi::invocation(parameter(i)?);
        let ty = substitute(&arrow, generics, bindings);
        let CoreType::Arrow { params, .. } = &ty else {
            return None;
        };
        params
            .iter()
            .all(|domain| {
                !domain.contains_deferred() && !contains_generic_parameter(domain, generics)
            })
            .then_some((slot, ty))
    })
}

pub(super) fn contextual_lambda_type(
    argument: &CoreExpr,
    expected: &CoreType,
    generic_params: &[String],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreType> {
    let CoreExpr::Lam { params, body, .. } = argument else {
        return None;
    };
    let CoreType::Arrow {
        params: parameter_types,
        return_type,
    } = expected
    else {
        return None;
    };
    if params.len() != parameter_types.len()
        || parameter_types
            .iter()
            .any(|ty| contains_generic_parameter(ty, generic_params))
    {
        return None;
    }
    let mut locals = variables.clone();
    for (pattern, ty) in params.iter().zip(parameter_types) {
        super::pattern_types::bind_pattern_types_with_templates(
            pattern,
            ty,
            &mut locals,
            templates,
            module,
        );
    }
    let result = contextual_literal_type(body, return_type)
        .or_else(|| infer_type(body, &locals, templates, module))
        .or_else(|| {
            (!contains_generic_parameter(return_type, generic_params))
                .then(|| return_type.as_ref().clone())
        })?;
    Some(CoreType::Arrow {
        params: parameter_types.clone(),
        return_type: Box::new(result),
    })
}
