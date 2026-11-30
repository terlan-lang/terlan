//! Collection mutation and empty-constructor specialization helpers.

use std::collections::HashMap;

use crate::terlan_typeck::{
    CoreExpr, CoreIntrinsicCall, CoreIntrinsicId, CorePrimitiveIntrinsic, CoreType,
};

use super::support::{list_element, normalize_empty_collection_constructor};
use super::type_helpers::{is_dynamic_type, map_elements, nominal_type_key, set_element};
use super::{FunctionSignature, FunctionTypes};

/// Persistent collection mutation returns the new receiver value. Its
/// specialized result is therefore the authoritative type of the compiler-
/// generated receiver rebinding, even after generic declaration metadata has
/// been removed by late application specialization.
pub(super) fn persistent_collection_mutation(expr: &CoreExpr) -> bool {
    let CoreExpr::Intrinsic(call) = expr else {
        return false;
    };
    matches!(
        call.id,
        CoreIntrinsicId::Primitive(
            CorePrimitiveIntrinsic::ListPush
                | CorePrimitiveIntrinsic::ListClear
                | CorePrimitiveIntrinsic::MapPut
                | CorePrimitiveIntrinsic::MapRemove
                | CorePrimitiveIntrinsic::MapClear
                | CorePrimitiveIntrinsic::SetAdd
                | CorePrimitiveIntrinsic::SetRemove
                | CorePrimitiveIntrinsic::SetClear
        )
    )
}

/// Generated zero-argument source collection adapters contain no user code:
/// their sole value is the empty persistent collection. Lower them directly so
/// contextual specialization can retarget the intrinsic without retaining an
/// open generic adapter across a suspension boundary.
pub(super) fn empty_collection_constructor_adapter(
    function: &str,
    type_args: &[CoreType],
    signature: &FunctionSignature,
) -> Option<CoreIntrinsicCall> {
    let name = function.rsplit('.').next().unwrap_or(function);
    if !name.starts_with("$constructor_call_") || !signature.params.is_empty() {
        return None;
    }
    let values = signature
        .generic_params
        .iter()
        .cloned()
        .zip(
            type_args
                .iter()
                .cloned()
                .chain(std::iter::repeat(CoreType::Dynamic)),
        )
        .collect::<HashMap<_, _>>();
    let result = super::super::generic_specialization::substitute(
        &signature.result,
        &signature.generic_params,
        &values,
    );
    let set = set_element(&result).is_some();
    let intrinsic = if list_element(&result).is_some() {
        CorePrimitiveIntrinsic::ListNew
    } else if map_elements(&result).is_some() {
        CorePrimitiveIntrinsic::MapNew
    } else if set {
        CorePrimitiveIntrinsic::SetNew
    } else {
        return None;
    };
    let mut call = CoreIntrinsicCall {
        id: CoreIntrinsicId::Primitive(intrinsic),
        args: Vec::new(),
        return_type: result,
        effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
        span: crate::terlan_syntax::span::Span::new(0, 0),
    };
    normalize_empty_collection_constructor(&mut call);
    if set && set_element(&call.return_type).is_some_and(is_dynamic_type) {
        call.return_type = CoreType::Apply {
            constructor: "Set".to_string(),
            args: vec![CoreType::Named("Unit".to_string())],
        };
    }
    Some(call)
}

/// Receiver mutation closure initially preserves the checked generic receiver
/// in a cast. A later mutation witness may close that receiver to one concrete
/// collection; retain the concrete identity instead of reintroducing `K`/`V`.
pub(super) fn unresolved_nominal_collection(
    ty: &CoreType,
    functions: &FunctionTypes,
    module: &str,
) -> bool {
    let CoreType::Apply { constructor, .. } = ty else {
        return false;
    };
    if map_elements(ty).is_none() && set_element(ty).is_none() && list_element(ty).is_none() {
        return false;
    }
    let (owner, local) = constructor
        .rsplit_once('.')
        .unwrap_or((module, constructor));
    let key = nominal_type_key(local);
    let unresolved = |signature: &FunctionSignature| {
        super::super::generic_specialization::contains_generic_parameter(
            ty,
            &signature.generic_params,
        )
    };
    functions
        .get(&(owner.to_string(), key.clone(), 0))
        .is_some_and(unresolved)
        || (!constructor.contains('.')
            && functions
                .iter()
                .filter(|((_, candidate, arity), _)| candidate == &key && *arity == 0)
                .any(|(_, signature)| unresolved(signature)))
}

pub(super) fn same_collection_kind(left: &CoreType, right: &CoreType) -> bool {
    (map_elements(left).is_some() && map_elements(right).is_some())
        || (set_element(left).is_some() && set_element(right).is_some())
        || (list_element(left).is_some() && list_element(right).is_some())
}
