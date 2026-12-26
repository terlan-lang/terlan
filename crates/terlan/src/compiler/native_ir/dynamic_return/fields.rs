//! Existential fields of fixed-layout source declarations.
use crate::compiler::native_ir::standard_abi;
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
    prepare_shared_payload(payload, prepare_record);
    if let CoreType::Apply { constructor, args } = &mut call.return_type {
        if super::super::standard_abi::message(constructor) && args.len() == 1 {
            args[0] = payload.clone();
        }
    }
}

/// Shared values must agree on storage before specialization. This includes
/// messages, stored callbacks and records whose producers are not yet known.
pub(in crate::compiler::native_ir) fn prepare_shared_payload(
    payload: &mut CoreType,
    prepare_record: impl Fn(&str, &mut [CoreType]),
) {
    if matches!(payload, CoreType::Apply { .. }) || carries_values(payload) {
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
        let shared = carries_values(ty);
        let mut ty = ty.map_children(|child| {
            if shared {
                if let Some(slot) = shared_storage(child) {
                    return slot;
                }
            }
            project(child, prepare)
        });
        if let CoreType::Apply { constructor, args } = &mut ty {
            prepare(constructor, args);
        }
        ty
    }

    if ty.any_type(|part| {
        matches!(part, CoreType::Term | CoreType::Dynamic) || super::is_scalar_storage(part)
    }) {
        *ty = project(ty, &prepare_record);
    }
}

/// Shared containers carry one storage identity across producers and consumers.
/// Preserve the checked scalar proof in local expressions, but use the same
/// boxed element identity for a reader that cannot assume a scalar producer.
pub(in crate::compiler::native_ir) fn shared_scalar_storage(ty: &CoreType) -> Option<CoreType> {
    super::scalar_domain(ty).map(|domain| field_storage(&domain))
}

fn stores_arguments(constructor: &str, arity: usize) -> bool {
    standard_abi::tagged_application(constructor, arity)
        || arity == 1 && standard_abi::list(constructor)
        || arity == 2 && standard_abi::map(constructor)
}

/// Only follow positions that store values. A type argument on an
/// arbitrary nominal application may be phantom or describe a capability.
/// Standard tagged sums can appear before or after alias expansion.
pub(in crate::compiler::native_ir) fn carries_values(ty: &CoreType) -> bool {
    match ty {
        CoreType::List(_) | CoreType::Tuple(_) | CoreType::Map(_) => true,
        CoreType::Union(variants) => variants
            .iter()
            .all(super::super::structured_case::is_tagged_variant),
        CoreType::Apply { constructor, args } => stores_arguments(constructor, args.len()),
        _ => false,
    }
}

/// A specialized result must agree with its readers before branch literals
/// acquire producer-specific layouts. Visit only value-bearing slots. Opaque
/// arguments, callable signatures and existing storage proofs stay intact.
/// Report changes during the walk so callers need no preliminary type
/// scan and only render a new signature when a slot actually changed.
pub(in crate::compiler::native_ir) fn prepare_aggregate_result(result: &mut CoreType) -> bool {
    match result {
        CoreType::List(element) => prepare_result_slot(element),
        CoreType::Map(fields) => prepare_slots(fields.iter_mut().map(|field| &mut field.value)),
        CoreType::Tuple(fields) => prepare_product_fields(fields),
        CoreType::Union(variants) => prepare_variant_fields(variants),
        CoreType::Apply { constructor, args } if stores_arguments(constructor, args.len()) => {
            prepare_slots(args.iter_mut())
        }
        _ => false,
    }
}

fn prepare_slots<'a>(slots: impl Iterator<Item = &'a mut CoreType>) -> bool {
    let mut changed = false;
    for slot in slots {
        changed |= prepare_result_slot(slot);
    }
    changed
}

fn prepare_result_slot(ty: &mut CoreType) -> bool {
    if matches!(ty, CoreType::Term | CoreType::Dynamic) {
        *ty = field_storage(ty);
        true
    } else {
        prepare_aggregate_result(ty)
    }
}

fn stores_parameter(ty: &CoreType, parameter: &str) -> bool {
    let stores = |ty: &CoreType| stores_parameter(ty, parameter);
    match ty {
        CoreType::Named(name) => name == parameter,
        // A stored closure has a fixed invocation layout even when a type
        // parameter appears only in its input or result.
        CoreType::Arrow {
            params,
            return_type,
        } => params.iter().any(stores) || stores(return_type),
        CoreType::List(item) => stores(item),
        CoreType::Tuple(elements) => elements.iter().any(|element| match element {
            CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => stores(ty),
        }),
        CoreType::Map(fields) => fields.iter().any(|field| stores(&field.value)),
        CoreType::Apply { args, .. } | CoreType::Union(args) if carries_values(ty) => {
            args.iter().any(stores)
        }
        _ => false,
    }
}

/// A concrete record has one layout across producers, consumers and mailbox
/// descriptors. Follow the stored parameter through nested value containers.
pub(in crate::compiler::native_ir) fn prepare_record_storage(
    fields: &[CoreStructTypeField],
    parameters: &[String],
    args: &mut [CoreType],
) {
    for (param, arg) in parameters.iter().zip(args) {
        if fields
            .iter()
            .any(|field| stores_parameter(&field.ty, param))
        {
            prepare_shared_payload(arg, |_, _| {});
        }
    }
}

/// An inferred literal and a declared application must give each stored
/// parameter the same layout before branch joins. Only a declaration can
/// distinguish stored parameters from phantom ones.
pub(in crate::compiler::native_ir) fn prepare_stored_arguments<'a>(
    fields: impl Iterator<Item = &'a CoreType> + Clone,
    parameters: &[String],
    args: &mut [CoreType],
) {
    for (param, arg) in parameters.iter().zip(args) {
        // A stored callable fixes its entire invocation layout. A direct
        // parameter only fixes the slot being written. Do not reinterpret
        // elements of an existing collection or specialize a phantom.
        if fields
            .clone()
            .any(|ty| matches!(ty, CoreType::Arrow { .. }) && stores_parameter(ty, param))
        {
            prepare_shared_payload(arg, |_, _| {});
        } else if fields
            .clone()
            .any(|ty| matches!(ty, CoreType::Named(name) if name == param))
        {
            prepare_open_payload(arg);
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
            Some(CoreType::Union(variants)) => {
                prepare_variant_fields(variants);
            }
            _ => {}
        }
    }
}

/// A generic tagged value may acquire an explicit open slot only after
/// substitution. Use the same boxed field layout as a declared variant.
/// Existing scalar proofs and the tag itself remain unchanged.
pub(in crate::compiler::native_ir) fn prepare_variant_fields(variants: &mut [CoreType]) -> bool {
    if !variants
        .iter()
        .all(super::super::structured_case::is_tagged_variant)
    {
        return false;
    }
    let mut changed = false;
    for variant in variants {
        if let CoreType::Tuple(fields) = variant {
            if let Some((_, payload)) = fields.split_first_mut() {
                changed |= prepare_product_fields(payload);
            }
        }
    }
    changed
}

fn prepare_product_fields(fields: &mut [CoreTupleTypeElem]) -> bool {
    prepare_slots(fields.iter_mut().map(|field| match field {
        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
    }))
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
