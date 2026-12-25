//! Type predicates shared by scalar expression lowering.

use super::NativeType;
use crate::compiler::native_ir::standard_abi;

/// Reports whether an applied type uses a fixed aggregate or algebraic layout.
pub(super) fn managed_aggregate_constructor(constructor: &str) -> bool {
    standard_abi::option(constructor)
        || standard_abi::result(constructor)
        || constructor == "Array"
        || standard_abi::list(constructor)
        || standard_abi::map(constructor)
        || standard_abi::set(constructor)
        || standard_abi::iterator(constructor)
}

/// Reports whether native equality can compare the complete value in one word.
pub(super) fn native_word_equality(ty: NativeType) -> bool {
    matches!(
        ty,
        NativeType::Unit
            | NativeType::Int
            | NativeType::Float
            | NativeType::Bool
            | NativeType::Atom
    )
}
