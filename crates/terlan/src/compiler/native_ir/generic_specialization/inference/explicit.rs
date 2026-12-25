//! Explicit specialization follows the same receiver slots as type checking.
use super::*;
use crate::compiler::native_ir::empty_list_values;
use std::collections::HashSet;

/// Binds declaration-order type arguments before contextual argument inference.
fn explicit_type_bindings(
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

/// Keep inferred argument layouts and the substitutions which proved them
/// together. Replaying unification over the final layouts loses witnesses
/// from aliases, callbacks and parameters determined by trait bounds.
pub(in crate::compiler::native_ir::generic_specialization) struct ArgumentEvidence {
    pub(in crate::compiler::native_ir::generic_specialization) types: Vec<CoreType>,
    pub(in crate::compiler::native_ir::generic_specialization) substitution:
        HashMap<String, CoreType>,
}

pub(super) struct CallInputs<'a> {
    pub(super) substitution: HashMap<String, CoreType>,
    pub(super) explicit: bool,
    pub(super) receiver: Option<&'a CoreType>,
}

/// Select the checked receiver before solving dependent arguments. An
/// applied value can refine the symbolic owner of a generic receiver.
pub(super) fn select_argument_type(
    index: usize,
    ty: CoreType,
    receiver: Option<&CoreType>,
    parameters: &[String],
) -> CoreType {
    if let (0, Some(receiver)) = (index, receiver) {
        if receiver != &ty && !super::super::refines_receiver(receiver, &ty, parameters) {
            return receiver.clone();
        }
    }
    ty
}

/// During lookup, the expressions belong to the caller. During emission
/// the same conversions must be present in the rewritten operands.
pub(in crate::compiler::native_ir::generic_specialization) enum Arguments<'a> {
    Inspect(&'a [CoreExpr]),
    Rewrite(&'a mut [CoreExpr]),
}

pub(in crate::compiler::native_ir::generic_specialization) fn infer_generic_argument_types(
    template: &CoreFunction,
    arguments: Arguments<'_>,
    type_args: &[CoreType],
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    module: &str,
    receiver: Option<&CoreType>,
) -> Result<ArgumentEvidence, String> {
    let source: &[CoreExpr] = match &arguments {
        Arguments::Inspect(values) => values,
        Arguments::Rewrite(values) => values,
    };
    let substitution = explicit_type_bindings(template, type_args, source, templates, module)?;
    let mut owned;
    let arguments: &[CoreExpr] = if type_args.iter().any(is_open_domain) {
        let values = match arguments {
            Arguments::Inspect(values) => {
                owned = values.to_vec();
                &mut owned[..]
            }
            Arguments::Rewrite(values) => values,
        };
        for (parameter, argument) in template.params.iter().zip(values.iter_mut()) {
            if let Some(expected) = &parameter.core_ty {
                prepare_open_argument(argument, expected, &substitution);
            }
        }
        values
    } else {
        source
    };
    let inputs = CallInputs {
        substitution,
        explicit: !type_args.is_empty(),
        receiver,
    };
    infer_prepared_argument_types(template, arguments, inputs, variables, templates, module)
}

/// Result inference can already have solved a source binder to its shared
/// representation. Reproduce the same argument conversion during emission
/// as during inspection, including calls with other, output-only binders.
fn is_open_domain(ty: &CoreType) -> bool {
    matches!(ty, CoreType::Term | CoreType::Dynamic)
        || crate::compiler::native_ir::dynamic_return::is_open_field(ty)
}

/// Only literal containers expose their elements for conversion. Never
/// relabel a stored container or infer an open domain from a missing type.
fn prepare_open_argument(
    argument: &mut CoreExpr,
    expected: &CoreType,
    bindings: &HashMap<String, CoreType>,
) {
    use crate::compiler::native_ir::dynamic_return;
    match (argument, expected) {
        (value, CoreType::Named(name)) => {
            let Some(domain) = bindings.get(name).filter(|ty| is_open_domain(ty)) else {
                return;
            };
            let mut storage = domain.clone();
            dynamic_return::prepare_open_payload(&mut storage);
            if matches!(value, CoreExpr::Cast {target_type, ..} if *target_type == storage) {
                return;
            }
            if let Some(boxed) = dynamic_return::boxed_field(value, &storage) {
                *value = boxed;
            }
        }
        (CoreExpr::Tuple(values), CoreType::Tuple(fields)) => {
            for (value, field) in values.iter_mut().zip(fields) {
                let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) = field;
                prepare_open_argument(value, ty, bindings);
            }
        }
        (CoreExpr::List(values), CoreType::List(item)) => {
            for value in values {
                prepare_open_argument(value, item, bindings);
            }
        }
        (CoreExpr::Map(values), CoreType::Map(fields)) => {
            for value in values {
                if let Some(field) = fields.iter().find(|field| field.key == value.key) {
                    prepare_open_argument(&mut value.value, &field.value, bindings);
                }
            }
        }
        _ => {}
    }
}
