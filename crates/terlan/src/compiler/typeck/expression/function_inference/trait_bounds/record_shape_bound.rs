//! Proves value constraints on TypeScript records and dictionaries.

use super::*;
use crate::support::js_binding_registry::{self, TypeScriptRecordShape, TypeScriptValueShape};

pub(super) fn check(actual: &Type, target: &Type, ctx: &ExprInferContext<'_>) -> Option<bool> {
    if let Some(shape) = record_argument(target, "Partial") {
        return Some(actual == target || partial_value(actual, shape, ctx, 0));
    }
    if dictionary_value(target).is_some() {
        return Some(satisfies(actual, target, ctx, 0));
    }
    let expected_fields = declared_fields(declared_shape(target, ctx)?, ctx)?;
    let actual_fields = record_fields(actual, ctx)?;
    matches_fields(&actual_fields, &expected_fields, ctx, 0).then_some(true)
}

fn partial_value(actual: &Type, shape: &Type, ctx: &ExprInferContext<'_>, depth: usize) -> bool {
    if depth >= 64
        || matches!(shape, Type::Dynamic | Type::Placeholder | Type::Var(_))
        || !record_fields(actual, ctx).map_or_else(
            || super::record_payload::raw_value(actual, ctx),
            |fields| {
                fields
                    .iter()
                    .all(|field| super::record_payload::raw_value(&field.value, ctx))
            },
        )
    {
        return false;
    }
    if let Type::Union(arms) = actual {
        return !arms.is_empty()
            && arms
                .iter()
                .all(|arm| partial_value(arm, shape, ctx, depth + 1));
    }
    if let Type::Union(arms) = shape {
        return arms
            .iter()
            .any(|arm| partial_value(actual, arm, ctx, depth + 1));
    }
    // TypeScript's Partial over unknown has no required keys. Its empty
    // object constraint still excludes null and undefined.
    if is_host_unknown(shape) {
        return !matches!(actual, Type::Named { module: Some(module), name, .. }
            if matches!((module.as_str(), name.as_str()),
                ("std.js.Null", "Null") | ("std.js.Undefined", "Undefined") | ("std.js.Unknown", "Unknown")));
    }
    if actual == shape || matches!(actual, Type::Never) {
        return true;
    }
    if let Some(value) = dictionary_value(shape) {
        if let Some(actual_value) = dictionary_value(actual) {
            return satisfies(&actual_value, &value, ctx, depth + 1);
        }
        return record_fields(actual, ctx).is_some_and(|fields| {
            fields
                .iter()
                .all(|field| satisfies(&field.value, &value, ctx, depth + 1))
        });
    }
    let Some(fields) = record_fields(actual, ctx) else {
        // A homomorphic Partial preserves primitive values.
        return !matches!(actual, Type::Named { .. }) && satisfies(actual, shape, ctx, depth + 1);
    };
    if let Some(expected) = record_fields(shape, ctx) {
        return fields.iter().all(|field| {
            expected
                .iter()
                .find(|candidate| candidate.key == field.key)
                .is_some_and(|candidate| satisfies(&field.value, &candidate.value, ctx, depth + 1))
        });
    }
    if let Some(super::record_string_key::RecordKeys::Finite(keys)) =
        super::record_string_key::record_keys(shape, ctx)
    {
        return fields.iter().all(|field| {
            keys.contains(&field.key)
                && public_record_field(shape.clone(), &field.key, ctx)
                    .is_some_and(|expected| satisfies(&field.value, &expected, ctx, depth + 1))
        });
    }
    false
}

fn satisfies(actual: &Type, target: &Type, ctx: &ExprInferContext<'_>, depth: usize) -> bool {
    if depth >= 64 || matches!(actual, Type::Dynamic | Type::Placeholder | Type::Var(_)) {
        return false;
    }
    let depth = depth + 1;
    if matches!(actual, Type::Never) || actual == target || is_host_unknown(target) {
        return true;
    }
    if let Type::Union(arms) = actual {
        return !arms.is_empty() && arms.iter().all(|arm| satisfies(arm, target, ctx, depth));
    }
    if let Type::Union(arms) = target {
        return arms.iter().any(|arm| satisfies(actual, arm, ctx, depth));
    }
    if let Some(target_value) = dictionary_value(target) {
        if let Some(actual_value) = dictionary_value(actual) {
            return satisfies(&actual_value, &target_value, ctx, depth);
        }
        return record_fields(actual, ctx).is_some_and(|fields| {
            fields
                .iter()
                .all(|field| satisfies(&field.value, &target_value, ctx, depth))
        });
    }
    if let Some(expected_fields) = record_fields(target, ctx) {
        return record_fields(actual, ctx).is_some_and(|actual_fields| {
            matches_fields(&actual_fields, &expected_fields, ctx, depth)
        });
    }
    matches!((actual, target), (Type::LiteralAtom(_), Type::Binary))
        || accepts_fixed_arity_callback(actual, target)
        || is_subtype_with_aliases(actual, target, ctx.aliases)
        || matches!(target, Type::Named { .. }) && proves_named_bound(actual, target, ctx)
}

fn accepts_fixed_arity_callback(actual: &Type, target: &Type) -> bool {
    // TypeScript's (...args: never[]) => unknown admits fixed-arity
    // functions, since it imposes neither a reachable input nor a result type.
    matches!(actual, Type::Function { .. } | Type::Callable { .. })
        && matches!(target, Type::Named { module: Some(module), name, args }
            if module == "std.js.Callable" && name == "VariadicCallable"
                && matches!(args.as_slice(), [Type::Named { module: Some(module), name, args }]
                    if module == "std.js.Callable" && name == "NeverArguments" && args.is_empty()))
}

fn matches_fields(
    actual: &[MapFieldType],
    expected: &[MapFieldType],
    ctx: &ExprInferContext<'_>,
    depth: usize,
) -> bool {
    // A nonempty type must share a field with an all-optional record.
    if !actual.is_empty()
        && !expected.is_empty()
        && expected.iter().all(|field| !field.required)
        && !actual
            .iter()
            .any(|field| expected.iter().any(|other| field.key == other.key))
    {
        return false;
    }
    expected.iter().all(|field| {
        let Some(candidate) = actual.iter().find(|actual| actual.key == field.key) else {
            return !field.required;
        };
        (!field.required || candidate.required)
            && satisfies(&candidate.value, &field.value, ctx, depth)
    })
}

fn dictionary_value(ty: &Type) -> Option<Type> {
    crate::compiler::typeck::type_system::record_property_at::dictionary_type(ty)
        .map(|(value, _)| value)
}

fn record_argument<'a>(ty: &'a Type, type_name: &str) -> Option<&'a Type> {
    let Type::Named {
        module: Some(module),
        name,
        args,
    } = ty
    else {
        return None;
    };
    let [value] = args.as_slice() else {
        return None;
    };
    (name == type_name && matches!(module.as_str(), "std.js.Record" | "std.js")).then_some(value)
}

pub(super) fn is_host_unknown(ty: &Type) -> bool {
    matches!(ty, Type::Named { module: Some(module), name, args }
        if name == "Unknown" && args.is_empty() && matches!(module.as_str(), "std.js" | "std.js.Unknown"))
}

fn record_fields(ty: &Type, ctx: &ExprInferContext<'_>) -> Option<Vec<MapFieldType>> {
    match ty {
        Type::Map(fields) => Some(
            fields
                .iter()
                .cloned()
                .map(|mut field| {
                    if let Ok(key) = serde_json::from_str::<String>(&field.key) {
                        field.key = key;
                    }
                    field
                })
                .collect(),
        ),
        Type::Named { .. } => declared_fields(declared_shape(ty, ctx)?, ctx),
        _ => None,
    }
}

pub(super) fn declares_no_field(ty: &Type, key: &str, ctx: &ExprInferContext<'_>) -> bool {
    record_fields(ty, ctx).is_some_and(|fields| fields.iter().all(|field| field.key != key))
}

pub(super) fn declared_field(
    ty: &Type,
    key: &str,
    required: bool,
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    let field = declared_shape(ty, ctx)?
        .iter()
        .find(|field| (!required || field.required) && field.key == key)?;
    declared_type(&field.value, ctx)
}

pub(super) fn has_no_required_fields(ty: &Type, ctx: &ExprInferContext<'_>) -> bool {
    match ty {
        Type::Map(fields) => fields.iter().all(|field| !field.required),
        Type::Named {
            module: Some(module),
            name,
            args,
        } if args.len() == 1
            && matches!(
                (module.as_str(), name.as_str()),
                ("std.js" | "std.js.Record", "Record")
                    | ("std.js" | "std.js.ReadonlyRecord", "ReadonlyRecord")
            ) =>
        {
            true
        }
        _ => {
            declared_shape(ty, ctx).is_some_and(|fields| fields.iter().all(|field| !field.required))
        }
    }
}

pub(super) fn declared_shape(
    ty: &Type,
    ctx: &ExprInferContext<'_>,
) -> Option<&'static TypeScriptRecordShape> {
    let Type::Named { module, name, args } = ty else {
        return None;
    };
    if !args.is_empty() {
        return None;
    }
    let path =
        crate::terlan_hir::public_type_path(module.as_deref().unwrap_or(ctx.current_module), name);
    js_binding_registry::typescript_record_shape(&path)
}

fn declared_fields(
    fields: &TypeScriptRecordShape,
    ctx: &ExprInferContext<'_>,
) -> Option<Vec<MapFieldType>> {
    fields
        .iter()
        .map(|field| {
            Some(MapFieldType {
                key: field.key.clone(),
                required: field.required,
                readonly: field.readonly,
                value: declared_type(&field.value, ctx)?,
            })
        })
        .collect()
}

fn declared_type(shape: &TypeScriptValueShape, ctx: &ExprInferContext<'_>) -> Option<Type> {
    let ty = crate::compiler::typeck::type_system::record_property_at::declared_type(shape)?;
    Some(structural_evidence_type(&ty, ctx, &HashMap::new()))
}
