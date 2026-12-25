//! Shared metadata helpers for managed constructor layouts.

use crate::compiler::native_ir::standard_abi;
use crate::terlan_typeck::CoreType;

use super::{NativeConstructorLayouts, NativeType};

/// Maps a checked member index to the physical tag used by the managed ABI.
/// Source order still selects the member's fields. An expanded Option shares
/// its identity with Option[T], whose None and Some tags are fixed regardless
/// of the order in which the source listed or inferred the two alternatives.
pub(in crate::compiler::native_ir) fn structural_discriminant(ty: &CoreType, index: u32) -> u32 {
    let CoreType::Union(members) = ty else {
        return index;
    };
    if matches!(members.first(), Some(CoreType::Tuple(_)))
        && super::super::expression::structural_option_payload(ty).is_some()
    {
        return match index {
            0 => 1,
            1 => 0,
            _ => index,
        };
    }
    index
}

/// Normalizes compiler-owned facade fields that have one public managed ABI.
pub(in crate::compiler::native_ir) fn canonical_structural_field_name(
    canonical: &str,
    variant: &str,
    index: usize,
    source_name: Option<&str>,
) -> Option<String> {
    let option = canonical
        .strip_prefix("Apply(")
        .and_then(|applied| applied.split_once(';'))
        .is_some_and(|(constructor, _)| standard_abi::option(constructor));
    if option && variant == "Some" && index == 0 {
        Some("value".to_string())
    } else {
        source_name.map(str::to_string)
    }
}

/// Recovers the checked semantic type carried by a managed native value.
///
/// Continuation lowering retains the compact native representation for local
/// variables. Collection literals assembled from those variables still need
/// the original semantic element type so their List schema remains identical
/// to the checked program rather than becoming an opaque managed collection.
pub(in crate::compiler::native_ir) fn result_core_type_for_native(
    result: NativeType,
    layouts: &NativeConstructorLayouts,
) -> Option<CoreType> {
    let mut matches = layouts
        .for_result(result)
        .filter_map(|layout| layout.result_core_type.as_ref());
    let first = matches.next()?;
    matches
        .all(|candidate| candidate == first)
        .then(|| first.clone())
}
