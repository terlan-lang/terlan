use super::*;
use crate::compiler::native_ir::standard_abi;

/// Functionalizes one mutable collection receiver call for the persistent AOT
/// heap while retaining the source-level `Unit` result.
///
/// A source binding such as `_result = values.push(value)` mutates `values`
/// conceptually. The native managed heap instead returns a new persistent
/// collection. Bind that new value to `values`, then insert a `Unit` binding
/// for `_result`. Sequence lowering already binds discarded receiver calls
/// directly to the receiver and therefore needs no extra binding.
pub(super) fn functionalize_collection_receiver_binding(
    binding: &mut CoreLetBinding,
    variables: &HashMap<String, CoreType>,
) -> Option<CorePattern> {
    // A constructor or generic specialization may only now have supplied
    // the receiver layout. Capture the same branch exits as early linking.
    super::super::application::mutable_receivers::thread_owners(binding, variables, |value| {
        collection_owner(value, variables).cloned()
    });
    let receiver_name = collection_owner(&binding.value, variables)?;
    if matches!(&binding.pattern, CorePattern::Var(name) if name == receiver_name) {
        return None;
    }
    Some(std::mem::replace(
        &mut binding.pattern,
        CorePattern::Var(receiver_name.clone()),
    ))
}

fn collection_owner<'a>(
    value: &'a CoreExpr,
    variables: &HashMap<String, CoreType>,
) -> Option<&'a String> {
    let CoreExpr::MutableReceiverCall {
        receiver,
        method,
        args,
        ..
    } = value
    else {
        return None;
    };
    let CoreExpr::Var(name) = receiver.as_ref() else {
        return None;
    };
    let (intrinsic, _) = typed_receiver_intrinsic(variables.get(name)?, method, args.len() + 1)?;
    intrinsic.requires_receiver_writeback().then_some(name)
}

/// A receiver remains a lexical place until mutation is functionalized. Folding
/// a bottom read here would lose the binding before a callback is instantiated.
pub(super) fn specialize_receiver(
    expr: &mut CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    match expr {
        CoreExpr::Var(name) => variables
            .get(name)
            .cloned()
            .or_else(|| CoreType::implicit_value(name)),
        _ => specialize_expr(expr, variables, functions, module),
    }
}

pub(super) fn specialize_intrinsic_arguments(
    call: &mut CoreIntrinsicCall,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<Vec<Option<CoreType>>> {
    let mutating_list = matches!(
        call.id,
        CoreIntrinsicId::Primitive(
            CorePrimitiveIntrinsic::ListPush | CorePrimitiveIntrinsic::ListClear
        )
    );
    let mut types = call
        .args
        .iter_mut()
        .enumerate()
        .map(|(index, argument)| {
            if index == 0 && mutating_list {
                specialize_receiver(argument, variables, functions, module)
            } else {
                specialize_expr(argument, variables, functions, module)
            }
        })
        .collect::<Vec<_>>();
    if call.id == CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListPush) {
        if let Some(receiver_type) = types.first().cloned().flatten() {
            let refined = refine_mutating_receiver(
                &mut call.args[0],
                Some(receiver_type),
                "push",
                &types[1..],
            )?;
            types[0] = Some(refined);
        }
    }
    if let (CoreIntrinsicId::Primitive(id), Some(Some(actual))) = (&call.id, types.first_mut()) {
        if super::super::empty_list_values::is_bottom_list(actual) {
            if let Some(element) = list_result_element(id, &call.return_type).filter(|ty| {
                !ty.contains_dynamic() && !ty.contains_deferred() && **ty != CoreType::Never
            }) {
                let expected = CoreType::List(Box::new(element.clone()));
                super::super::empty_list_values::coerce(&mut call.args[0], actual, &expected);
                *actual = expected;
            }
        }
    }
    if let Some(Some(receiver)) = types.first() {
        retain_operand_domains(call, receiver);
    }
    Some(types)
}

/// Element operations consume the same representation as collection literals.
/// Use the checked receiver before lowering discards its element types. Casts
/// keep a scalar's concrete tag and leave already boxed operands unchanged.
fn retain_operand_domains(call: &mut CoreIntrinsicCall, receiver: &CoreType) {
    use CorePrimitiveIntrinsic as P;
    let CoreIntrinsicId::Primitive(id) = &call.id else {
        return;
    };
    let (key, value) = match id {
        P::ListPush => (list_element(receiver), None),
        P::SetAdd | P::SetRemove | P::SetContains => (set_element(receiver), None),
        P::MapGet | P::MapTake | P::MapPut | P::MapRemove | P::MapContainsKey => {
            let Some((key, value)) = map_elements(receiver) else {
                return;
            };
            (Some(key), Some(value))
        }
        _ => return,
    };
    for (argument, expected) in call.args.iter_mut().skip(1).zip([key, value]) {
        let Some(expected) = expected else { continue };
        if (*expected == CoreType::Number
            || super::super::dynamic_return::is_scalar_storage(expected))
            && !matches!(argument, CoreExpr::Cast {target_type,..} if target_type == expected)
        {
            let value = std::mem::replace(argument, CoreExpr::Atom("Unit".into()));
            *argument = CoreExpr::Cast {
                expr: Box::new(value),
                target_type: expected.clone(),
            };
        }
    }
}

/// A push changes the new collection value, never the earlier binding's type.
pub(super) fn refine_mutating_receiver(
    receiver: &mut CoreExpr,
    receiver_type: Option<CoreType>,
    method: &str,
    argument_types: &[Option<CoreType>],
) -> Option<CoreType> {
    let ty = receiver_type?;
    if method == "push" && super::super::empty_list_values::is_bottom_list(&ty) {
        let element = argument_types.first()?.as_ref()?.clone();
        let refined = CoreType::List(Box::new(element));
        super::super::empty_list_values::coerce(receiver, &ty, &refined);
        Some(refined)
    } else {
        Some(ty)
    }
}

/// Unknown rebinding types invalidate earlier witnesses until instantiation.
pub(super) fn replace_binding_type(
    pattern: &CorePattern,
    ty: Option<&CoreType>,
    variables: &mut HashMap<String, CoreType>,
) {
    for name in super::super::expression::free_variable_analysis::pattern_bound_names(pattern) {
        variables.remove(&name);
    }
    if let Some(ty) = ty {
        bind_pattern(pattern, ty, variables);
    }
}

/// A checked List[Never] can contain no values. Materialize its empty value at
/// each read so independent consumers can supply independent concrete schemas.
/// Only reads are replaced: the binding's producer still executes exactly once.
pub(super) fn specialize_variable(
    expr: &mut CoreExpr,
    variables: &HashMap<String, CoreType>,
) -> Option<CoreType> {
    let CoreExpr::Var(name) = expr else {
        return None;
    };
    let ty = variables
        .get(name)
        .cloned()
        .or_else(|| CoreType::implicit_value(name))?;
    if super::super::empty_list_values::is_bottom_list(&ty) {
        *expr = CoreExpr::Cast {
            expr: Box::new(CoreExpr::List(Vec::new())),
            target_type: ty.clone(),
        };
    }
    Some(ty)
}

/// Empty constructors retain uninhabited slots when no consumer supplies a type.
pub(super) fn normalize_empty_collection_constructor(call: &mut CoreIntrinsicCall) {
    if call.id == CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListNew)
        && (is_deferred_type(&call.return_type)
            || list_element(&call.return_type).is_some_and(is_deferred_type))
    {
        call.return_type = CoreType::List(Box::new(CoreType::Never));
    }
    if call.id == CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapNew) {
        match &mut call.return_type {
            CoreType::Apply { constructor, args }
                if matches!(constructor.as_str(), "Map" | "std.collections.Map.Map")
                    && args.len() == 2 =>
            {
                for slot in args {
                    if is_deferred_type(slot) {
                        *slot = CoreType::Never;
                    }
                }
            }
            CoreType::Named(name) if name == "Map" => {
                call.return_type = CoreType::Apply {
                    constructor: "Map".to_string(),
                    args: vec![CoreType::Never, CoreType::Never],
                };
            }
            _ => {}
        }
    }
}

pub(in crate::compiler::native_ir) fn indexed_element(ty: &CoreType) -> Option<&CoreType> {
    list_element(ty).or_else(|| super::super::collections::fixed_array(ty).map(|(_, item)| item))
}

/// Preserve the fixed shape on the literal through calls, including when
/// declaration coverage retains forwarders that would otherwise be inlined.
pub(super) fn array_literal(items: &mut Vec<CoreExpr>, element: CoreType) -> (CoreExpr, CoreType) {
    let ty = super::super::collections::array_type(items.len(), element);
    (
        CoreExpr::Cast {
            expr: Box::new(CoreExpr::List(std::mem::take(items))),
            target_type: ty.clone(),
        },
        ty,
    )
}

/// Persist collection types inferred from callable signatures. The final schema
/// inventory cannot reconstruct a list element's type from a call name alone.
pub(super) fn preserve_inferred_list_type(
    expr: &mut CoreExpr,
    ty: &CoreType,
    functions: &FunctionTypes,
    module: &str,
) {
    if super::super::collections::managed_collection_layouts([ty]).is_ok() {
        specialize_expected_collection_new(expr, ty, functions, module);
    }
}

/// Visits every checked homogeneous element and merges its type witnesses.
/// Empty nested lists contribute Never, which concrete siblings can refine.
pub(super) fn specialize_elements(
    items: &mut [CoreExpr],
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    let mut witness = Some(CoreType::Never);
    let mut members = Some(Vec::new());
    for item in items {
        let inferred = specialize_expr(item, variables, functions, module);
        match (&mut members, &inferred) {
            (Some(members), Some(CoreType::Union(variants))) => members.extend(variants.clone()),
            (Some(members), Some(ty)) => members.push(ty.clone()),
            (_, None) => members = None,
            _ => {}
        }
        merge_witness(&mut witness, inferred);
    }
    witness.or_else(|| {
        let members = members?;
        let mut distinct = Vec::new();
        for member in members {
            if member != CoreType::Never && !distinct.contains(&member) {
                distinct.push(member);
            }
        }
        (distinct.len() > 1).then_some(CoreType::Union(distinct))
    })
}

/// Missing evidence invalidates the whole join; later siblings cannot restore it.
pub(super) fn merge_witness(witness: &mut Option<CoreType>, inferred: Option<CoreType>) {
    *witness = witness
        .take()
        .zip(inferred)
        .and_then(|(prior, next)| super::super::structured_case::merge_control_types(prior, next));
}

/// Callback inputs derived during overload resolution carry source domains.
/// After scalar producers acquire storage, refine a shared generic slot only
/// if the callback itself proves storage for precisely the declared domain.
pub(super) fn specialize_argument(
    value: &mut CoreExpr,
    expected: Option<&CoreType>,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    use super::super::{dynamic_return, generic_specialization};
    if let (
        CoreExpr::Lam {
            parameter_types, ..
        },
        Some(CoreType::Arrow {
            params,
            return_type,
        }),
    ) = (&*value, expected)
    {
        let open = |ty: &Option<CoreType>| matches!(ty, Some(CoreType::Term | CoreType::Dynamic));
        if parameter_types.iter().any(open) {
            if let Some(output) =
                generic_specialization::callback_output(value, params, return_type, open, |expr| {
                    specialize_expr(expr, variables, functions, module)
                })
            {
                if let CoreExpr::Lam {
                    parameter_types, ..
                } = value
                {
                    for (input, param) in parameter_types.iter_mut().zip(params) {
                        if param == return_type.as_ref()
                            && input.as_ref().is_some_and(|ty| {
                                dynamic_return::matches_scalar_storage(ty, &output)
                            })
                        {
                            *input = Some(output.clone());
                        }
                    }
                }
            }
        }
    }
    specialize_expr(value, variables, functions, module)
}

pub(super) fn specialize_lambda(
    params: &[CorePattern],
    parameter_types: &[Option<CoreType>],
    body: &mut CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    let locals =
        super::super::generic_specialization::lambda_type_scope(params, parameter_types, variables);
    let result = specialize_expr(body, &locals, functions, module);
    super::super::generic_specialization::lambda_signature(params, parameter_types, result)
}

/// Intrinsics retain their result type but no parameter signature for metadata
/// assembly. Preserve inferred list operands through the normal checked-argument
/// path so lists of factory results retain their runtime collection descriptor.
pub(super) fn preserve_list_operands(
    args: &mut [CoreExpr],
    types: &[Option<CoreType>],
    functions: &FunctionTypes,
    module: &str,
) {
    for (argument, inferred) in args.iter_mut().zip(types) {
        if let Some(ty @ CoreType::List(_)) = inferred {
            if matches!(argument, CoreExpr::List(_))
                && super::super::collections::managed_collection_layouts([ty]).is_ok()
            {
                specialize_expected_collection_new(argument, ty, functions, module);
            }
        }
    }
}

pub(super) fn visit_children(
    expr: &mut CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) {
    let mut visit = |expr: &mut CoreExpr| {
        specialize_expr(expr, variables, functions, module);
    };
    match expr {
        CoreExpr::Tuple(items) | CoreExpr::Array(items) => items.iter_mut().for_each(&mut visit),
        CoreExpr::Index { base, index } => {
            visit(base);
            visit(index);
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            visit(expr);
            generators
                .iter_mut()
                .for_each(|generator| visit(&mut generator.source));
            guards.iter_mut().for_each(&mut visit);
        }
        CoreExpr::Map(fields) => fields.iter_mut().for_each(|field| visit(&mut field.value)),
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            fields.iter_mut().for_each(|field| visit(&mut field.value));
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            visit(base);
            fields.iter_mut().for_each(|field| visit(&mut field.value));
        }
        CoreExpr::FieldAccess { base, .. } | CoreExpr::RecordAccess { base, .. } => visit(base),
        CoreExpr::ConstructorChain { args, record, .. } => {
            args.iter_mut().for_each(&mut visit);
            visit(record);
        }
        CoreExpr::ConstructorCall { args, .. } => args.iter_mut().for_each(&mut visit),
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            visit(receiver);
            args.iter_mut().for_each(&mut visit);
        }
        CoreExpr::FunctionCall { callee, args } => {
            visit(callee);
            args.iter_mut().for_each(&mut visit);
        }
        CoreExpr::SqlQuery { parameters, .. } => parameters.iter_mut().for_each(&mut visit),
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            visit(body);
            for clause in of_clauses.iter_mut().chain(catch_clauses) {
                if let Some(guard) = clause.guard.as_mut() {
                    visit(guard);
                }
                visit(&mut clause.body);
            }
            if let Some(after) = after_clause {
                visit(&mut after.trigger);
                visit(&mut after.body);
            }
        }
        _ => {}
    }
}

pub(super) use super::super::generic_specialization::bind_pattern_types as bind_pattern;

pub(in crate::compiler::native_ir) use standard_abi::list_element;

pub(super) fn iterator_element(ty: &CoreType) -> Option<&CoreType> {
    match ty {
        CoreType::Apply { constructor, args }
            if standard_abi::iterator(constructor) && args.len() == 1 =>
        {
            Some(&args[0])
        }
        _ => None,
    }
}

pub(super) fn function_signature<'a>(
    functions: &'a FunctionTypes,
    module: &str,
    function: &str,
    arity: usize,
) -> Option<&'a FunctionSignature> {
    if let Some(signature) = functions
        .get(&(module.to_string(), function.to_string(), arity))
        .or_else(|| {
            function.rsplit_once('.').and_then(|(owner, name)| {
                functions.get(&(owner.to_string(), name.to_string(), arity))
            })
        })
    {
        return Some(signature);
    }
    // A qualified identity may be an unresolved trait operation. Its missing
    // signature is not permission to borrow an unrelated provider's result.
    if function.contains('.') {
        return None;
    }
    let name = function;
    let mut matches = functions
        .iter()
        .filter(|((_, candidate, candidate_arity), _)| {
            candidate == name && *candidate_arity == arity
        })
        .map(|(_, signature)| signature);
    let signature = matches.next()?;
    matches.next().is_none().then_some(signature)
}

/// Substitute available argument witnesses before retaining a call's result.
/// Unresolved parameters remain symbolic context for structural constructors;
/// the monomorphizer, not this early collection pass, owns complete inference.
pub(super) fn instantiated_result_type(
    signature: &FunctionSignature,
    type_args: &[CoreType],
    argument_types: &[Option<CoreType>],
) -> Option<CoreType> {
    use super::super::generic_specialization::{contains_generic_parameter, substitute, unify};

    if !contains_generic_parameter(&signature.result, &signature.generic_params) {
        return Some(signature.result.clone());
    }
    if (!type_args.is_empty() && type_args.len() != signature.generic_params.len())
        || argument_types.len() != signature.params.len()
    {
        return None;
    }
    let mut values = signature
        .generic_params
        .iter()
        .cloned()
        .zip(type_args.iter().cloned())
        .collect();
    for (parameter, argument) in signature.params.iter().zip(argument_types) {
        if let Some(argument) = argument {
            unify(parameter, argument, &signature.generic_params, &mut values).ok()?;
        }
    }
    // Unifying T with itself records no substitution. A caller that supplied
    // T through a parameter still owns that symbolic result.
    let supplied = |parameter: &[String]| {
        signature
            .params
            .iter()
            .zip(argument_types)
            .any(|(ty, actual)| {
                contains_generic_parameter(ty, parameter)
                    && actual
                        .as_ref()
                        .is_some_and(|ty| contains_generic_parameter(ty, parameter))
            })
    };
    // A partial result cast would bind a caller's pattern to a callee-local
    // name. A parameter in an argument position still needs a witness from
    // that argument, which may await trait resolution or field projection.
    for name in &signature.generic_params {
        let parameter = std::slice::from_ref(name);
        // An empty accumulator can otherwise turn a forwarded List[T] into
        // List[Never]. Replacing reads of that binding with [] loses data.
        if type_args.is_empty() && values.get(name) == Some(&CoreType::Never) && supplied(parameter)
        {
            values.remove(name);
        }
        if values.contains_key(name) || !contains_generic_parameter(&signature.result, parameter) {
            continue;
        }
        // Keep symbolic list element context for collection constructors.
        // An output-only variable still needs the monomorphizer's evidence.
        let list_context = list_element(&signature.result).is_some()
            && signature
                .params
                .iter()
                .any(|ty| contains_generic_parameter(ty, parameter));
        if !list_context && !supplied(parameter) {
            return None;
        }
    }
    Some(substitute(
        &signature.result,
        &signature.generic_params,
        &values,
    ))
}

/// Retains the checked Effect result through intrinsic replacement and aliases.
/// Reuses the declaration's generic constraints instead of guessing from fields,
/// callback input types or an unrelated user-defined type named Effect.
pub(super) fn specialize_declared_effect_result(
    call: &mut CoreIntrinsicCall,
    argument_types: &[Option<CoreType>],
    functions: &FunctionTypes,
) {
    if call.id != CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmEffectRun)
        || call.args.len() != 1
        || !matches!(argument_types, [Some(_)])
    {
        return;
    }
    let Some(effect) =
        functions.get(&("std.core.Effect".to_string(), nominal_type_key("Effect"), 0))
    else {
        return;
    };
    let [value] = effect.generic_params.as_slice() else {
        return;
    };
    // Intrinsic calls do not keep the source `run` function reachable. The
    // canonical type declaration survives executable-function pruning instead.
    let signature = FunctionSignature {
        generic_params: effect.generic_params.clone(),
        params: vec![effect.result.clone()],
        result: CoreType::Named(value.clone()),
    };
    if let Some(result) = instantiated_result_type(&signature, &[], argument_types) {
        call.return_type = result;
    }
}

pub(super) fn is_bytes(ty: &CoreType) -> bool {
    matches!(ty, CoreType::Named(name) if standard_abi::bytes(name))
}

pub(super) fn is_bitstring(ty: &CoreType) -> bool {
    match ty {
        CoreType::Binary => true,
        CoreType::Named(name) => standard_abi::binary(name),
        _ => false,
    }
}
