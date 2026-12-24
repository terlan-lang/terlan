//! Per-use layout adaptation for the unique checked List[Never] value.

use std::collections::HashMap;

use super::{NativeConstructorLayouts, NativeType};
use crate::terlan_typeck::{
    CoreExpr, CoreIntrinsicId, CoreLetBinding, CorePattern, CorePrimitiveIntrinsic, CoreType,
};

#[cfg(test)]
#[path = "empty_list_values_test.rs"]
mod tests;

/// Contextual typing can wrap the same empty literal in several list casts.
pub(super) fn without_list_casts(mut value: &CoreExpr) -> &CoreExpr {
    while let CoreExpr::Cast {
        expr,
        target_type: CoreType::List(_),
    } = value
    {
        value = expr;
    }
    value
}

pub(super) fn is_literal(value: &CoreExpr) -> bool {
    matches!(without_list_casts(value), CoreExpr::List(items) if items.is_empty())
}

pub(super) fn is_bottom_list(ty: &CoreType) -> bool {
    matches!(ty, CoreType::List(element) if element.as_ref() == &CoreType::Never)
}

/// Equality can refine an empty list from its peer, but cannot use the
/// absence of elements to specialize a generic producer to Never. Compare
/// matching layers so that [[]] can still give [] its outer list layout.
pub(super) fn provides_comparison_context(mut own: Option<&CoreType>, mut peer: &CoreType) -> bool {
    while let CoreType::List(element) = peer {
        if element.as_ref() == &CoreType::Never {
            // Equal joined types still need to reach every branch. In
            // particular, [empty] and [] can both yield List[List[Never]].
            return own == Some(peer);
        }
        own = match own {
            Some(CoreType::List(item)) if item.as_ref() == &CoreType::Never => return true,
            Some(CoreType::List(item)) => Some(item),
            _ => None,
        };
        peer = element;
    }
    true
}

/// Complete a checked empty list's element layout without replacing evidence
/// from another argument. In List[Entry[T]], the empty value has no Entry
/// from which unification could recover T.
pub(super) fn bind_missing_element_parameters(
    expected: &CoreType,
    parameters: &[String],
    bindings: &mut HashMap<String, CoreType>,
) {
    let CoreType::List(element) = expected else {
        return;
    };
    for name in parameters {
        if !bindings.contains_key(name)
            && super::generic_specialization::contains_generic_parameter(
                element,
                std::slice::from_ref(name),
            )
        {
            bindings.insert(name.clone(), CoreType::Never);
        }
    }
}

/// Applies a checked consumer layout after native lexical types are available.
/// Bare literals already use the boundary's expected type; other bottom values
/// reuse ordinary coercion so effectful producers still execute exactly once.
pub(super) fn at_boundary(
    value: &CoreExpr,
    expected: &CoreType,
    variables: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Option<CoreExpr> {
    if !matches!(expected, CoreType::List(_))
        || is_bottom_list(expected)
        || matches!(value, CoreExpr::List(items) if items.is_empty())
    {
        return None;
    }
    let bottom = CoreType::List(Box::new(CoreType::Never));
    let bottom_native = NativeType::from_core(&bottom)?;
    if super::infer_native_type_with_constructors(value, variables, functions, constructors)
        != Some(bottom_native)
    {
        return None;
    }
    let mut adapted = value.clone();
    coerce(&mut adapted, &bottom, expected);
    Some(adapted)
}

/// Refines only the uninhabited element type. A producer is evaluated once before
/// constructing the consumer's empty value; no concrete collection is retyped.
pub(super) fn coerce(expr: &mut CoreExpr, actual: &CoreType, expected: &CoreType) {
    if !is_bottom_list(actual) || !matches!(expected, CoreType::List(_)) || actual == expected {
        return;
    }
    let empty = CoreExpr::Cast {
        expr: Box::new(CoreExpr::List(Vec::new())),
        target_type: expected.clone(),
    };
    let source = std::mem::replace(expr, empty.clone());
    let is_pure_empty = matches!(&source, CoreExpr::Var(_))
        || is_literal(&source)
        || matches!(
            &source,
            CoreExpr::Intrinsic(call)
                if call.id == CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListNew)
                    && call.args.is_empty()
        );
    if !is_pure_empty {
        *expr = CoreExpr::Let {
            bindings: vec![CoreLetBinding {
                pattern: CorePattern::Var("$aot_empty_source".to_string()),
                value: source,
            }],
            body: Box::new(empty),
        };
    }
}
