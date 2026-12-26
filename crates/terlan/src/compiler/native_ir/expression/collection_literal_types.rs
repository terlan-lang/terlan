//! Contextual aggregate literals and homogeneous collection type recovery.

use crate::terlan_typeck::{CoreExpr, CoreType};

use super::NativeType;

/// Collection specialization may have annotated a literal before the
/// consumer's generic arguments were known. Only a compatible wider
/// context can replace this provisional layout. A cast of a stored value
/// or a representation-changing conversion must remain intact.
pub(in crate::compiler::native_ir) fn contextual_literal(
    argument: &CoreExpr,
    expected: &CoreType,
) -> bool {
    match argument {
        CoreExpr::Cast { expr, target_type } => {
            needs_contextual_type(expr)
                && super::super::structured_case::control_type_covers(expected, target_type)
        }
        _ => needs_contextual_type(argument),
    }
}

pub(in crate::compiler::native_ir) fn needs_contextual_type(expr: &CoreExpr) -> bool {
    matches!(
        expr,
        CoreExpr::List(_)
            | CoreExpr::Tuple(_)
            | CoreExpr::Map(_)
            | CoreExpr::ConstructorCall { .. }
    )
}

/// A fresh product can use checked boxes for its open slots. A cast of a
/// variable, call or projection already has storage and cannot be relabeled.
/// Check keys independent of evaluation order. The typed constructor checks
/// every field against its destination before emitting the aggregate.
pub(in crate::compiler::native_ir) fn open_literal(expr: &CoreExpr, expected: &CoreType) -> bool {
    use super::super::dynamic_return::is_open_field;
    match (expr, expected) {
        (CoreExpr::List(_), CoreType::List(element)) => element.any_type(is_open_field),
        (CoreExpr::Map(values), CoreType::Map(fields)) => {
            values.len() == fields.len()
                && expected.any_type(is_open_field)
                && values.iter().all(|value| {
                    value.required && fields.iter().any(|field| field.key == value.key)
                })
        }
        _ => false,
    }
}

/// Resolve managed layouts from the native witness already inferred for
/// this element. A declaration-specific constructor still takes precedence.
pub(super) fn inferred_collection_literal_type(
    expr: &CoreExpr,
    constructors: Option<&super::NativeConstructorLayouts>,
    infer: &mut dyn FnMut(&CoreExpr) -> Option<NativeType>,
) -> Option<CoreType> {
    let CoreExpr::List(items) = expr else {
        return None;
    };
    homogeneous_list_type(items, |item| {
        if matches!(item, CoreExpr::List(_)) {
            return inferred_collection_literal_type(item, constructors, infer);
        }
        infer(item).and_then(|ty| match ty {
            NativeType::Unit => Some(CoreType::unit()),
            NativeType::Int => Some(CoreType::Int),
            NativeType::Float => Some(CoreType::Float),
            NativeType::Bool => Some(CoreType::Bool),
            NativeType::Atom => Some(CoreType::Atom),
            NativeType::StringRef => Some(CoreType::String),
            NativeType::BytesRef => Some(CoreType::Named("Bytes".into())),
            NativeType::BinaryRef => Some(CoreType::Named("BitString".into())),
            NativeType::ManagedRef(_) => {
                let layouts = constructors?;
                super::constructor_result_core_type(item, layouts).or_else(|| {
                    super::super::constructors::result_core_type_for_native(ty, layouts)
                })
            }
        })
    })
}

/// Recover a homogeneous list from a concrete witness, regardless of its
/// position. Empty literals retain the typechecker's uninhabited element type.
pub(in crate::compiler::native_ir) fn homogeneous_list_type(
    items: &[CoreExpr],
    infer: impl FnMut(&CoreExpr) -> Option<CoreType>,
) -> Option<CoreType> {
    let types = items.iter().map(infer).collect::<Vec<_>>();
    homogeneous_type(items, &types)
}

/// Receiver dispatch and generic specialization must see the same element
/// types. When checked values have distinct layouts, keep every alternative.
/// Layout selection itself still requires a homogeneous representation.
pub(in crate::compiler::native_ir) fn checked_list_type(
    items: &[CoreExpr],
    infer: impl FnMut(&CoreExpr) -> Option<CoreType>,
) -> Option<CoreType> {
    let types = items.iter().map(infer).collect::<Vec<_>>();
    homogeneous_type(items, &types).or_else(|| {
        let mut members = Vec::new();
        for ty in types {
            match ty? {
                CoreType::Union(arms) => members.extend(arms),
                ty => members.push(ty),
            }
        }
        let mut distinct = std::collections::HashSet::new();
        members.retain(|ty| ty != &CoreType::Never && distinct.insert(ty.contract_text()));
        (members.len() > 1).then(|| CoreType::List(Box::new(CoreType::Union(members))))
    })
}

fn homogeneous_type(items: &[CoreExpr], types: &[Option<CoreType>]) -> Option<CoreType> {
    if items.is_empty() {
        return Some(CoreType::List(Box::new(CoreType::Never)));
    }
    let mut known = types.iter().flatten();
    let first = known.next()?.clone();
    let element = known.try_fold(first, |element, ty| {
        super::super::structured_case::merge_control_types(element, ty.clone())
    })?;
    items
        .iter()
        .zip(types)
        .all(|(item, ty)| ty.is_some() || empty_list_shape_matches(item, &element))
        .then(|| CoreType::List(Box::new(element)))
}

fn empty_list_shape_matches(expr: &CoreExpr, expected: &CoreType) -> bool {
    match (expr, expected) {
        (CoreExpr::List(items), CoreType::List(element)) => items
            .iter()
            .all(|item| empty_list_shape_matches(item, element)),
        _ => false,
    }
}
