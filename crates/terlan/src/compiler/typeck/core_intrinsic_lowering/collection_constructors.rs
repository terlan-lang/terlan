//! Canonical std collection constructors lower after semantic identity resolution.

use super::*;
use crate::terlan_typeck::core_proof::CoreCallableSignature;
use crate::terlan_typeck::visit_core_expr_mut;

/// Replaces only resolved std collection constructors with their Core intrinsics.
/// User-defined constructors with the same short names remain ordinary calls.
pub(crate) fn lower_collection_constructors(
    clauses: &mut HashMap<CoreCallableSignature, Vec<CoreFunctionClause>>,
) {
    for clause in clauses.values_mut().flatten() {
        for summary in clause
            .guard
            .iter_mut()
            .chain(std::iter::once(&mut clause.body))
        {
            if let Some(expr) = summary.core_expr.as_mut() {
                visit_core_expr_mut(expr, &mut lower_constructor);
            }
        }
    }
}

fn lower_constructor(expr: &mut CoreExpr) {
    let CoreExpr::ConstructorCall {
        constructor_identity: Some(identity),
        type_args,
        args,
        ..
    } = expr
    else {
        return;
    };
    let identity = identity.split('/').next().unwrap_or(identity);
    let replacement = match identity {
        "std.collections.List.List" => lower_list(type_args, args),
        "std.collections.Map.Map" => lower_map(type_args, args),
        "std.collections.Set.Set" => lower_set(type_args, args),
        "std.core.Object.Object" => lower_object(type_args, args),
        "std.js.Array.Array" => lower_js_array(type_args, args),
        _ => None,
    };
    if let Some(replacement) = replacement {
        *expr = replacement;
    }
}

fn lower_js_array(type_args: &[CoreType], args: &[CoreExpr]) -> Option<CoreExpr> {
    if !args.is_empty() {
        return None;
    }
    let element = match type_args {
        [element] => element.clone(),
        [] => CoreType::Never,
        _ => return None,
    };
    Some(CoreExpr::Intrinsic(CoreIntrinsicCall {
        id: CoreIntrinsicId::NativeOperation {
            operation: "std.js.Array.from_list".into(),
            parameter_types: vec![CoreType::List(Box::new(element.clone()))],
        },
        args: vec![CoreExpr::List(Vec::new())],
        return_type: CoreType::Apply {
            constructor: "std.js.Array.Array".into(),
            args: vec![element],
        },
        effects: CoreEffectSet {
            effects: vec!["js-host".into()],
        },
        span: Span::new(0, 0),
    }))
}

fn lower_list(type_args: &[CoreType], args: &mut Vec<CoreExpr>) -> Option<CoreExpr> {
    let values = std::mem::take(args);
    let Some(element) = type_args.first().filter(|_| type_args.len() == 1) else {
        return Some(CoreExpr::List(values));
    };
    let return_type = CoreType::List(Box::new(element.clone()));
    if values.is_empty() {
        Some(intrinsic(
            CorePrimitiveIntrinsic::ListNew,
            Vec::new(),
            return_type,
        ))
    } else {
        Some(CoreExpr::Cast {
            expr: Box::new(CoreExpr::List(values)),
            target_type: return_type,
        })
    }
}

fn lower_map(type_args: &[CoreType], args: &mut Vec<CoreExpr>) -> Option<CoreExpr> {
    let (key, value) = match type_args {
        [key, value] => (key.clone(), value.clone()),
        [] if args.is_empty() => (CoreType::Never, CoreType::Never),
        _ => return None,
    };
    lower_map_values(key, value, args)
}

fn lower_object(type_args: &[CoreType], args: &mut Vec<CoreExpr>) -> Option<CoreExpr> {
    let value = match type_args {
        [value] => value.clone(),
        [] if args.is_empty() => CoreType::Never,
        _ => return None,
    };
    lower_map_values(CoreType::String, value, args)
}

fn lower_map_values(key: CoreType, value: CoreType, args: &mut Vec<CoreExpr>) -> Option<CoreExpr> {
    let values = std::mem::take(args);
    let return_type = CoreType::Apply {
        constructor: "Map".into(),
        args: vec![key, value],
    };
    if values.is_empty() {
        Some(intrinsic(
            CorePrimitiveIntrinsic::MapNew,
            Vec::new(),
            return_type,
        ))
    } else {
        Some(intrinsic(
            CorePrimitiveIntrinsic::MapFromEntries,
            vec![CoreExpr::List(values)],
            return_type,
        ))
    }
}

fn lower_set(type_args: &[CoreType], args: &mut Vec<CoreExpr>) -> Option<CoreExpr> {
    let element = match type_args {
        [element] => element.clone(),
        [] if args.is_empty() => CoreType::Never,
        _ => return None,
    };
    let values = std::mem::take(args);
    let return_type = CoreType::Apply {
        constructor: "Set".into(),
        args: vec![element],
    };
    if values.is_empty() {
        Some(intrinsic(
            CorePrimitiveIntrinsic::SetNew,
            Vec::new(),
            return_type,
        ))
    } else {
        Some(intrinsic(
            CorePrimitiveIntrinsic::SetFromList,
            vec![CoreExpr::List(values)],
            return_type,
        ))
    }
}

fn intrinsic(
    primitive: CorePrimitiveIntrinsic,
    args: Vec<CoreExpr>,
    return_type: CoreType,
) -> CoreExpr {
    CoreExpr::Intrinsic(CoreIntrinsicCall {
        id: CoreIntrinsicId::Primitive(primitive),
        args,
        return_type,
        effects: core_pure_effect_set(),
        span: Span::new(0, 0),
    })
}
