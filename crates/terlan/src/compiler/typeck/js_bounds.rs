use super::*;

/// Selects a literal-key overload for a positional call to a generated JavaScript export.
pub(super) fn fixed_host_function(
    expr: &crate::terlan_syntax::SyntaxExprOutput,
    module: &str,
    function: &str,
) -> Option<(&'static str, usize)> {
    use crate::terlan_syntax::SyntaxExprKind;

    let key = expr.children.get(1)?;
    if key.kind != SyntaxExprKind::Binary
        || !expr.type_args.is_empty()
        || expr.arg_names.iter().any(Option::is_some)
    {
        return None;
    }
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let arity = expr.children.len() - 1;
    if let Some(projection) =
        registry.fixed_key_module_function(module, function, key.text.as_deref()?, arity)
    {
        return Some((projection, 1));
    }
    let literals = expr.children[1..]
        .iter()
        .take_while(|argument| argument.kind == SyntaxExprKind::Binary)
        .map_while(|argument| argument.text.as_deref())
        .collect::<Vec<_>>();
    registry.closed_key_module_function(module, function, &literals, arity)
}

pub(super) fn is_js_callable_bound(name: &str) -> bool {
    matches!(name, "std.js.Callable" | "std.js.Callable.Callable")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum JsShapeBound {
    StringKeyed,
    PropertyKeyed,
    ObjectLike,
}

impl JsShapeBound {
    pub(super) fn description(self) -> &'static str {
        match self {
            Self::StringKeyed => "a string-keyed JavaScript record",
            Self::PropertyKeyed => "a JavaScript record with property-key index evidence",
            Self::ObjectLike => "a non-primitive JavaScript object",
        }
    }
}

pub(super) fn js_shape_bound(name: &str, ctx: &ExprInferContext<'_>) -> Option<JsShapeBound> {
    let name = name.strip_prefix("std.js.Record.").or_else(|| {
        let import = ctx.imported_traits.get(name)?;
        (import.source_module == "std.js.Record").then_some(import.source_name.as_str())
    })?;
    match name {
        "StringKeyed" => Some(JsShapeBound::StringKeyed),
        "PropertyKeyed" => Some(JsShapeBound::PropertyKeyed),
        "ObjectLike" => Some(JsShapeBound::ObjectLike),
        _ => None,
    }
}

pub(super) fn is_typescript_method_bound(name: &str, ctx: &ExprInferContext<'_>) -> bool {
    use crate::support::js_binding_registry::METHOD_APPLICATION_BOUND;
    name == METHOD_APPLICATION_BOUND
        || ctx.imported_traits.get(name).is_some_and(|import| {
            METHOD_APPLICATION_BOUND
                .strip_prefix(&import.source_module)
                .and_then(|suffix| suffix.strip_prefix('.'))
                == Some(import.source_name.as_str())
        })
}

pub(super) fn requires_js_specialization(name: &str, ctx: &ExprInferContext<'_>) -> bool {
    is_js_callable_bound(name)
        || js_shape_bound(name, ctx).is_some()
        || js_record_field_bound(name, ctx).is_some()
        || is_js_record_string_key_bound(name, ctx)
        || js_record_payload_bound(name, ctx).is_some()
        || is_typescript_method_bound(name, ctx)
}

pub(super) fn js_record_field_bound(
    name: &str,
    ctx: &ExprInferContext<'_>,
) -> Option<crate::support::js_binding_registry::RecordFieldBound> {
    use crate::support::js_binding_registry::RecordFieldBound;
    if is_js_record_bound(name, "FieldType", ctx) {
        Some(RecordFieldBound::Required)
    } else if is_js_record_bound(name, "ConditionalFieldType", ctx) {
        Some(RecordFieldBound::Conditional)
    } else if is_js_record_bound(name, "PropertyType", ctx) {
        Some(RecordFieldBound::Property)
    } else if is_js_record_bound(name, "RecordPropertyType", ctx) {
        Some(RecordFieldBound::RecordProperty)
    } else if is_js_record_bound(name, "KeyDependentFieldType", ctx) {
        Some(RecordFieldBound::KeyDependent)
    } else {
        None
    }
}

pub(super) fn is_js_record_string_key_bound(name: &str, ctx: &ExprInferContext<'_>) -> bool {
    is_js_record_bound(name, "StringKey", ctx) || is_js_record_bound(name, "WritableKey", ctx)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum JsRecordPayloadBound {
    RawValue,
    Omittable,
    NoRequiredFields,
}

pub(super) fn js_record_payload_bound(
    name: &str,
    ctx: &ExprInferContext<'_>,
) -> Option<JsRecordPayloadBound> {
    if is_js_record_bound(name, "RawValue", ctx) {
        Some(JsRecordPayloadBound::RawValue)
    } else if is_js_record_bound(name, "Omittable", ctx) {
        Some(JsRecordPayloadBound::Omittable)
    } else if is_js_record_bound(name, "NoRequiredFields", ctx) {
        Some(JsRecordPayloadBound::NoRequiredFields)
    } else {
        None
    }
}

pub(super) fn is_js_record_bound(name: &str, bound: &str, ctx: &ExprInferContext<'_>) -> bool {
    name.strip_prefix("std.js.Record.") == Some(bound)
        || ctx.imported_traits.get(name).is_some_and(|import| {
            import.source_module == "std.js.Record" && import.source_name == bound
        })
}
