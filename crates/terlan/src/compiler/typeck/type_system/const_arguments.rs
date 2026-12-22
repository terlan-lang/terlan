//! Preserve singleton integers when matching type arguments and fixed extents.

use super::{apply_subst, pretty_type, unify_component, ArraySize, HashMap, Type, TypeVarId};

/// Type arguments already carry checked identities. Widening a singleton
/// here would turn Buffer[2] into Buffer[Int] and lose the equality with
/// Array[N, T]. Ordinary value arguments still widen through bind_var.
pub(super) fn unify_type_argument(
    left: &Type,
    right: &Type,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    match (left, right) {
        (Type::Var(id), Type::LiteralInt(value)) | (Type::LiteralInt(value), Type::Var(id)) => {
            bind_integer_parameter(*id, Type::LiteralInt(*value), subst).map_err(|()| {
                format!(
                    "expected {} found {}",
                    pretty_type(&apply_subst(left, subst)),
                    pretty_type(&apply_subst(right, subst))
                )
            })
        }
        _ => unify_component(left, right, subst),
    }
}

/// Unifies the compile-time size component of two array types.
///
/// Const-generic parameters deliberately retain their integer singleton value;
/// ordinary type-variable binding widens integer literals to `Int`, which would
/// erase the array identity needed by `Array[N, T]`.
pub(super) fn unify_array_sizes(
    left: ArraySize,
    right: ArraySize,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), ()> {
    match (left, right) {
        (ArraySize::Known(left), ArraySize::Known(right)) if left == right => Ok(()),
        (ArraySize::Param(left), ArraySize::Param(right)) if left == right => Ok(()),
        (ArraySize::Param(id), ArraySize::Known(value))
        | (ArraySize::Known(value), ArraySize::Param(id)) => bind_integer_parameter(
            id,
            Type::LiteralInt(i64::try_from(value).map_err(|_| ())?),
            subst,
        ),
        (ArraySize::Param(left), ArraySize::Param(right)) => {
            bind_integer_parameter(left, Type::Var(right), subst)
        }
        (ArraySize::Known(_), ArraySize::Known(_)) => Err(()),
    }
}

pub(super) fn bind_integer_parameter(
    id: TypeVarId,
    value: Type,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), ()> {
    // Resolve both endpoints before joining them. A second constraint may
    // revisit the same constant through a different variable chain.
    let resolve = |mut current: Type| {
        for _ in 0..=subst.len() {
            match current {
                Type::Var(next) => match subst.get(&next) {
                    Some(bound) => current = bound.clone(),
                    None => return Ok(current),
                },
                Type::LiteralInt(_) => return Ok(current),
                _ => return Err(()),
            }
        }
        Err(())
    };
    match (resolve(Type::Var(id))?, resolve(value)?) {
        (left, right) if left == right => Ok(()),
        (Type::Var(key), other) | (other, Type::Var(key)) => {
            subst.insert(key, other);
            Ok(())
        }
        _ => Err(()),
    }
}
