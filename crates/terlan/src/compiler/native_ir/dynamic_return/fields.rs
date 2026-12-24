//! Existential fields of fixed-layout source declarations.
use crate::terlan_typeck::{
    CoreExpr, CoreModule, CoreStructTypeField, CoreTupleTypeElem, CoreType,
};

const DYNAMIC_FIELD: &str = "$aot.dynamic_field";
const TERM_FIELD: &str = "$aot.term_field";

pub(in crate::compiler::native_ir) fn is_open_field(ty: &CoreType) -> bool {
    field_domain(ty).is_some()
}

pub(super) fn field_domain(ty: &CoreType) -> Option<CoreType> {
    match ty {
        CoreType::Named(name) if name == TERM_FIELD => Some(CoreType::Term),
        CoreType::Named(name) if name == DYNAMIC_FIELD => Some(CoreType::Dynamic),
        _ => None,
    }
}

fn field_storage(ty: &CoreType) -> CoreType {
    match ty {
        CoreType::Dynamic => CoreType::Named(DYNAMIC_FIELD.into()),
        CoreType::Term => CoreType::Named(TERM_FIELD.into()),
        other => other.clone(),
    }
}

/// A mailbox may receive unrelated producers. An explicitly open payload
/// needs the same checked box as a fixed field, even when this sender has
/// already proved a narrower scalar representation. Keep the two source
/// domains distinct for selective receive and leave inferred slots alone.
pub(in crate::compiler::native_ir) fn prepare_mailbox_storage(
    call: &mut crate::terlan_typeck::CoreIntrinsicCall,
    prepare_record: impl Fn(&str, &mut [CoreType]),
) {
    use crate::terlan_typeck::CoreIntrinsicId;
    let (CoreIntrinsicId::VmProcessSendMessage(payload)
    | CoreIntrinsicId::VmProcessReceiveMessage(payload)) = &mut call.id
    else {
        return;
    };
    prepare_mailbox_payload(payload, prepare_record);
    if let CoreType::Apply { constructor, args } = &mut call.return_type {
        if super::super::standard_abi::message(constructor) && args.len() == 1 {
            args[0] = payload.clone();
        }
    }
}

/// A receiver can be specialized before it sees any sender. Project its
/// record fields with the exact same witnesses as final layout selection.
pub(in crate::compiler::native_ir) fn prepare_mailbox_payload(
    payload: &mut CoreType,
    prepare_record: impl Fn(&str, &mut [CoreType]),
) {
    if matches!(payload, CoreType::Apply { .. } | CoreType::List(_)) {
        prepare_nested_record_storage(payload, prepare_record);
    } else {
        prepare_open_payload(payload);
    }
}

pub(in crate::compiler::native_ir) fn prepare_open_payload(payload: &mut CoreType) {
    if let Some(storage) = shared_storage(payload) {
        *payload = storage;
    }
}

fn shared_storage(ty: &CoreType) -> Option<CoreType> {
    match ty {
        CoreType::Dynamic | CoreType::Term => Some(field_storage(ty)),
        _ => shared_scalar_storage(ty),
    }
}

/// A receiver can precede its sender, and substituting the arguments of a
/// retained struct can introduce applications after the storage pass. Visit
/// those applications bottom up without unfolding recursive declarations.
pub(in crate::compiler::native_ir) fn prepare_nested_record_storage(
    ty: &mut CoreType,
    prepare_record: impl Fn(&str, &mut [CoreType]),
) {
    fn project(ty: &CoreType, prepare: &impl Fn(&str, &mut [CoreType])) -> CoreType {
        let mut ty = ty.map_children(|child| project(child, prepare));
        match &mut ty {
            CoreType::Apply { constructor, args } => prepare(constructor, args),
            CoreType::List(item) => prepare_open_payload(item),
            _ => {}
        }
        ty
    }

    if ty.any_type(|part| {
        matches!(part, CoreType::Term | CoreType::Dynamic) || super::is_scalar_storage(part)
    }) {
        *ty = project(ty, &prepare_record);
    }
}

/// A list carries one element witness through every producer and consumer.
/// Preserve the checked scalar proof in local expressions, but use the same
/// boxed element identity for a reader that cannot assume a scalar producer.
pub(in crate::compiler::native_ir) fn shared_scalar_storage(ty: &CoreType) -> Option<CoreType> {
    super::scalar_domain(ty).map(|domain| field_storage(&domain))
}

fn list_leaf(mut ty: &CoreType) -> &CoreType {
    while let CoreType::List(element) = ty {
        ty = element;
    }
    ty
}

/// A concrete record has one layout across producers, consumers and mailbox
/// descriptors. A binder can name the field or the element of a list field.
/// Never infer storage from phantom parameters or unrelated nominal types.
pub(in crate::compiler::native_ir) fn prepare_record_storage(
    fields: &[CoreStructTypeField],
    parameters: &[String],
    args: &mut [CoreType],
) {
    for (param, arg) in parameters.iter().zip(args) {
        if fields
            .iter()
            .any(|field| matches!(list_leaf(&field.ty), CoreType::Named(name) if name == param))
        {
            let mut slot = arg;
            while let CoreType::List(element) = slot {
                slot = element;
            }
            prepare_open_payload(slot);
        }
    }
}

/// A fixed field can receive unrelated native values at different construction
/// sites. Keep its source domain distinct and require a checked box at each
/// write. Generic parameters and inferred expression types still specialize
/// from their producers. Only explicit, direct fields have this contract.
pub(in crate::compiler::native_ir) fn prepare_field_storage(cores: &mut [CoreModule]) {
    for declaration in cores.iter_mut().flat_map(|core| &mut core.types) {
        if !declaration.params.is_empty() || declaration.visibility.is_opaque() {
            continue;
        }
        match &mut declaration.core_body {
            Some(CoreType::Struct { fields, .. }) => {
                *fields = CoreStructTypeField::map_types(fields, field_storage);
            }
            Some(CoreType::Union(variants))
                if variants
                    .iter()
                    .all(super::super::structured_case::is_tagged_variant) =>
            {
                for variant in variants {
                    if let CoreType::Tuple(fields) = variant {
                        for field in fields.iter_mut().skip(1) {
                            let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) =
                                field;
                            *ty = field_storage(ty);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// Makes field erasure explicit so the ordinary checked-cast lowerer owns it.
pub(in crate::compiler::native_ir) fn boxed_field(
    value: &CoreExpr,
    expected: &CoreType,
) -> Option<CoreExpr> {
    if !matches!(expected, CoreType::Named(name) if name == super::super::effect_values::ERASED_VALUE_TYPE)
        && !is_open_field(expected)
    {
        return None;
    }
    Some(CoreExpr::Cast {
        expr: Box::new(value.clone()),
        target_type: expected.clone(),
    })
}
