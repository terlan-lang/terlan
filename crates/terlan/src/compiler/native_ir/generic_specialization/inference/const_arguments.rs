//! Infer literal argument types for const and conditional method parameters.

use super::*;
use crate::terlan_typeck::CoreMapTypeField;

pub(in crate::compiler::native_ir::generic_specialization) fn const_method_widened_fields(
    template: &CoreFunction,
    parameter: &CoreType,
) -> Option<&'static [serde_json::Value]> {
    if template.generic_bounds.iter().any(|bound| {
        let CoreType::Apply { constructor, args } = bound else {
            return false;
        };
        constructor == js_binding_registry::METHOD_APPLICATION_BOUND
            && matches!(&args[..], [CoreType::AtomLiteral(operation), _, input, _]
                if input == parameter && js_binding_registry::typescript_method_has_const_input(operation))
    }) {
        return Some(&[]);
    }

    // Generated callable results carry the same program as the argument bound.
    template.native_operation.as_ref()?;
    let CoreType::Apply { constructor, args } = template.core_return_type.as_ref()? else {
        return None;
    };
    let [CoreType::AtomLiteral(program), CoreType::Tuple(inputs)] = args.as_slice() else {
        return None;
    };
    if constructor != js_binding_registry::TYPESCRIPT_EVALUATE
        || !matches!(inputs.as_slice(), [CoreTupleTypeElem::Type(input)] if input == parameter)
    {
        return None;
    }
    js_binding_registry::typescript_argument_widened_fields(program)
}

pub(super) fn is_conditional_field_parameter(
    template: &CoreFunction,
    parameter: &CoreType,
) -> bool {
    template.generic_bounds.iter().any(|bound| {
        matches!(bound, CoreType::Apply { constructor, args }
            if constructor == js_binding_registry::RECORD_CONDITIONAL_FIELD_TYPE_BOUND
                && matches!(args.as_slice(), [_, _, value] if value == parameter))
    })
}

pub(super) fn infer_const_argument_type(
    expr: &CoreExpr,
    widened_fields: &[serde_json::Value],
    infer_leaf: &impl Fn(&CoreExpr) -> Option<CoreType>,
) -> Option<CoreType> {
    match expr {
        CoreExpr::Binary(source) => {
            let literal = serde_json::from_str::<String>(source).ok()?;
            Some(CoreType::Apply {
                constructor: js_binding_registry::STRING_LITERAL.into(),
                args: vec![CoreType::AtomLiteral(literal)],
            })
        }
        CoreExpr::Map(fields) => fields
            .iter()
            .map(|field| {
                let widened = widened_fields.iter().any(|key| {
                    key.as_str()
                        .is_some_and(|key| js_binding_registry::record_key_matches(&field.key, key))
                });
                let value = if widened {
                    infer_leaf(&field.value)?
                } else {
                    infer_const_argument_type(&field.value, &[], infer_leaf)?
                };
                Some(CoreMapTypeField {
                    key: field.key.clone(),
                    operator: ":".into(),
                    readonly: false,
                    value,
                })
            })
            .collect::<Option<_>>()
            .map(CoreType::Map),
        CoreExpr::List(items) | CoreExpr::Array(items) | CoreExpr::Tuple(items) => items
            .iter()
            .map(|item| {
                infer_const_argument_type(item, &[], infer_leaf).map(CoreTupleTypeElem::Type)
            })
            .collect::<Option<_>>()
            .map(CoreType::Tuple),
        _ => infer_leaf(expr),
    }
}
