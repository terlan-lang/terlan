//! Explicit specialization follows the same receiver slots as type checking.
use super::*;
use crate::compiler::native_ir::empty_list_values;

/// Binds declaration-order type arguments before contextual argument inference.
pub(in crate::compiler::native_ir::generic_specialization) fn explicit_type_bindings(
    template: &CoreFunction,
    type_args: &[CoreType],
    arguments: &[CoreExpr],
    templates: &CallableTemplates,
    module: &str,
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
    let mut bindings: HashMap<_, _> = slots
        .into_iter()
        .map(|index| declared[index].clone())
        .zip(type_args.iter().cloned())
        .collect();
    // With no payload, an explicit open domain supplies identity but no
    // element layout. Use its distinct tagged carrier only after proving
    // the producer returns the empty value. A populated list must obtain
    // storage from its actual elements, which need not be scalars.
    let Some(CoreType::List(element)) = &template.core_return_type else {
        return Ok(bindings);
    };
    let CoreType::Named(name) = element.as_ref() else {
        return Ok(bindings);
    };
    if let Some(storage) = bindings
        .get(name)
        .and_then(crate::compiler::native_ir::dynamic_return::scalar_storage)
    {
        if arguments.iter().all(empty_list_values::is_literal)
            && returns_empty_list(template, templates, module)
        {
            bindings.insert(name.clone(), storage);
        }
    }
    Ok(bindings)
}

/// Follow unambiguous forwarding calls, including a variadic adapter
/// passing an empty argument pack. Stop at recursion or unknown producers.
fn returns_empty_list<'a>(
    mut producer: &'a CoreFunction,
    templates: &'a CallableTemplates,
    module: &str,
) -> bool {
    let mut visited = HashSet::new();
    loop {
        if !visited.insert((&producer.name, producer.arity)) {
            return false;
        }
        let [clause] = producer.clauses.as_slice() else {
            return false;
        };
        let Some(body) = clause.body.core_expr.as_ref() else {
            return false;
        };
        match empty_list_values::without_list_casts(body) {
            CoreExpr::List(items) => return items.is_empty(),
            CoreExpr::Var(name) => return producer.params.iter().any(|p| p.name == *name),
            CoreExpr::Call { function, args, .. }
                if args.iter().all(empty_list_values::is_literal) =>
            {
                let owner = producer.name.rsplit_once('.').map_or(module, |(m, _)| m);
                let Some([next]) = callable_templates(templates, owner, function, args.len())
                else {
                    return false;
                };
                producer = next;
            }
            _ => return false,
        }
    }
}
