//! Explicit specialization follows the same receiver slots as type checking.
use super::*;

/// Binds declaration-order type arguments before contextual argument inference.
pub(in crate::compiler::native_ir::generic_specialization) fn explicit_type_bindings(
    template: &CoreFunction,
    type_args: &[CoreType],
) -> crate::compiler::native_ir::NativeIrResult<HashMap<String, CoreType>> {
    if type_args.is_empty() {
        return Ok(
            crate::compiler::native_ir::json_read::default_result(template)
                .into_iter()
                .collect(),
        );
    }
    let declared =
        crate::compiler::native_ir::dynamic_return::declared_parameters(&template.generic_params);
    // Source constructor adapters already checked the declared owner arity.
    // Their generated functions append clause-local witnesses for inference.
    let constructor_witnesses = type_args.len() < declared.len()
        && template
            .name
            .rsplit('.')
            .next()
            .is_some_and(|name| name.starts_with("$constructor_call_"))
        && declared[type_args.len()..].iter().all(|param| {
            template.generic_bounds.iter().any(|bound| {
                matches!(bound,
                CoreType::Apply { args, .. }
                if matches!(args.first(), Some(CoreType::Named(name)) if name == param))
            })
        });
    let receiver = (template.receiver_method
        || template
            .trait_method
            .as_ref()
            .is_some_and(|identity| identity.has_receiver))
    .then(|| template.params.first()?.core_ty.as_ref())
    .flatten();
    let slots = crate::terlan_typeck::explicit_method_slots(declared, type_args.len(), |name| {
        receiver.is_some_and(|ty| contains_generic_parameter(ty, std::slice::from_ref(name)))
    });
    if type_args.len() != slots.len() && !constructor_witnesses {
        return Err(format!(
            "error[native_ir.generic_arity]: `{}` expects {} type arguments, found {}",
            template.name,
            slots.len(),
            type_args.len(),
        )
        .into());
    }
    Ok(slots
        .into_iter()
        .map(|index| declared[index].clone())
        .zip(type_args.iter().cloned())
        .collect())
}
