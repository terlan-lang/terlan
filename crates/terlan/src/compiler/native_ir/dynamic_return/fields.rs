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

/// Only follow positions that store values. A type argument on an
/// arbitrary nominal application may be phantom or describe a capability.
/// Standard tagged sums can appear before or after alias expansion.
pub(in crate::compiler::native_ir) fn carries_values(ty: &CoreType) -> bool {
    use super::super::standard_abi;
    match ty {
        CoreType::List(_) | CoreType::Tuple(_) | CoreType::Map(_) => true,
        CoreType::Union(variants) => variants
            .iter()
            .all(super::super::structured_case::is_tagged_variant),
        CoreType::Apply { constructor, args } => {
            tagged_application(constructor, args.len())
                || args.len() == 1 && standard_abi::list(constructor)
                || args.len() == 2 && standard_abi::map(constructor)
        }
        _ => false,
    }
}

fn tagged_application(constructor: &str, arity: usize) -> bool {
    matches!(
        (constructor, arity),
        ("Option" | "std.core.Option" | "std.core.Option.Option", 1)
            | ("Result" | "std.core.Result" | "std.core.Result.Result", 2)
    )
}

/// Match the layout of a specialized product or sum across alias expansion.
/// A direct open field has no producer-specific scalar guarantee.
pub(in crate::compiler::native_ir) fn prepare_aggregate_result(result: &mut CoreType) {
    match result {
        CoreType::Tuple(fields) => prepare_product_fields(fields),
        CoreType::Union(variants) => prepare_variant_fields(variants),
        CoreType::Apply { constructor, args } if tagged_application(constructor, args.len()) => {
            for arg in args {
                if matches!(arg, CoreType::Term | CoreType::Dynamic) {
                    *arg = field_storage(arg);
                }
            }
        }
        _ => {}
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
    prepare_arguments(fields.iter().map(|field| &field.ty), parameters, args);
}

/// An inferred literal and a declared application must give each stored
/// parameter the same layout before branch joins. Only a declaration can
/// distinguish stored parameters from phantom ones.
pub(in crate::compiler::native_ir) fn prepare_stored_arguments<'a>(
    fields: impl Iterator<Item = &'a CoreType> + Clone,
    parameters: &[String],
    args: &mut [CoreType],
) {
    // Before specialization only a stored callable fixes a new invocation
    // layout. Preserve the checked types of existing collection producers.
    prepare_arguments(
        fields.filter(|ty| matches!(ty, CoreType::Arrow { .. })),
        parameters,
        args,
    );
}

fn prepare_arguments<'a>(
    fields: impl Iterator<Item = &'a CoreType> + Clone,
    parameters: &[String],
    args: &mut [CoreType],
) {
    for (param, arg) in parameters.iter().zip(args) {
        if fields.clone().any(|ty| stores_parameter(ty, param)) {
            prepare_shared_payload(arg, |_, _| {});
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
            Some(CoreType::Union(variants)) => prepare_variant_fields(variants),
            _ => {}
        }
    }
}

/// A generic tagged value may acquire an explicit open slot only after
/// substitution. Use the same boxed field layout as a declared variant.
/// Existing scalar proofs and the tag itself remain unchanged.
pub(in crate::compiler::native_ir) fn prepare_variant_fields(variants: &mut [CoreType]) {
    if !variants
        .iter()
        .all(super::super::structured_case::is_tagged_variant)
    {
        return;
    }
    for variant in variants {
        if let CoreType::Tuple(fields) = variant {
            if let Some((_, payload)) = fields.split_first_mut() {
                prepare_product_fields(payload);
            }
        }
    }
}

fn prepare_product_fields(fields: &mut [CoreTupleTypeElem]) {
    for field in fields {
        let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) = field;
        if matches!(ty, CoreType::Term | CoreType::Dynamic) {
            *ty = field_storage(ty);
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
