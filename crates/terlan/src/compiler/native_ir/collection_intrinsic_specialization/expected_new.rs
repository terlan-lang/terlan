use super::*;
use crate::compiler::native_ir::standard_abi;

#[path = "empty_mutation.rs"]
mod empty_mutation;

/// The enclosing union cast describes the destination. The inner tuple
/// cast describes the producer, including any different field labels.
/// Both specialization passes must retain it for native layout checks.
fn specialize_cast_input(
    expr: &mut CoreExpr,
    expected: &CoreType,
    functions: &FunctionTypes,
    module: &str,
) {
    if let (
        CoreType::Union(arms),
        CoreExpr::Cast {
            expr: source,
            target_type: ty @ CoreType::Tuple(_),
        },
    ) = (expected, &mut *expr)
    {
        if matches!(source.as_ref(), CoreExpr::Call { .. } | CoreExpr::Var(_))
            && arms
                .iter()
                .any(|arm| super::super::structured_case::control_types_equivalent(arm, ty))
        {
            specialize_expected_collection_new(source, ty, functions, module);
            return;
        }
    }
    specialize_expected_collection_new(expr, expected, functions, module);
}

/// Pushes a retained aggregate witness into its fields before projections can
/// remove the aggregate. Empty payloads must keep their checked element types.
pub(super) fn specialize_cast_contents(
    expr: &mut Box<CoreExpr>,
    target_type: &CoreType,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    specialize_cast_input(expr, target_type, functions, module);
    while matches!(expr.as_ref(), CoreExpr::Cast { target_type: inner, .. } if inner == target_type)
    {
        let CoreExpr::Cast { expr: inner, .. } =
            std::mem::replace(expr.as_mut(), CoreExpr::Atom("Unit".to_string()))
        else {
            unreachable!("matched cast")
        };
        *expr = inner;
    }
    if let CoreExpr::List(items) = expr.as_mut() {
        // The enclosing annotation already owns this list's schema.
        specialize_elements(items, variables, functions, module)
            .map(|element| CoreType::List(Box::new(element)))
    } else if let CoreExpr::RecordConstruct { fields, .. } = expr.as_mut() {
        for field in fields {
            specialize_expr(&mut field.value, variables, functions, module);
        }
        None
    } else {
        specialize_expr(expr, variables, functions, module)
    }
}

/// Only resolved parameter types may replace an argument's checked witness.
/// Generic parameters are contextualized by the monomorphizer after unification;
/// copying their declaration here would erase explicit types such as List[Binary].
pub(super) fn specialize_parameter_arguments(
    args: &mut [CoreExpr],
    actuals: &[Option<CoreType>],
    signature: &FunctionSignature,
    functions: &FunctionTypes,
    module: &str,
) {
    for ((argument, actual), expected) in args.iter_mut().zip(actuals).zip(&signature.params) {
        if super::super::generic_specialization::contains_generic_parameter(
            expected,
            &signature.generic_params,
        ) {
            continue;
        }
        // A suspending callee captures the parameter with its declared
        // union identity. Retain the producer's narrower identity inside
        // the cast so lowering can remap discriminants before the call.
        if let (Some(CoreType::Union(from)), CoreType::Union(to)) = (actual, expected) {
            if from != to
                && from.iter().all(|member| to.contains(member))
                && !super::super::union_values::is_boxed(expected)
                && to.iter().any(|member| matches!(member, CoreType::Tuple(_)))
            {
                let input = std::mem::replace(argument, CoreExpr::Atom("Unit".into()));
                *argument = CoreExpr::Cast {
                    expr: Box::new(input),
                    target_type: expected.clone(),
                };
                continue;
            }
        }
        specialize_expected_collection_new(argument, expected, functions, module);
        annotate_expected_structural_constructors(argument, expected);
    }
}

fn specialize_literal_elements(
    items: &mut [CoreExpr],
    element: &CoreType,
    functions: &FunctionTypes,
    module: &str,
) {
    for item in items {
        specialize_expected_collection_new(item, element, functions, module);
        annotate_expected_structural_constructors(item, element);
    }
}

pub(super) fn specialize_expected_collection_new(
    expr: &mut CoreExpr,
    expected: &CoreType,
    functions: &FunctionTypes,
    module: &str,
) {
    // Only structural consumers need a layout. In particular, a call's
    // result constrains the callee's generic arguments by declaration.
    // Projecting Ticket[Row] to String here can rewrite an unrelated
    // nested constructor argument to that type before unification.
    let resolved = match expr {
        CoreExpr::Call { .. }
        | CoreExpr::RemoteCall { .. }
        | CoreExpr::Let { .. }
        | CoreExpr::Case { .. }
        | CoreExpr::If { .. }
        | CoreExpr::Cast { .. } => None,
        _ => nominal_type(functions, module, expected),
    };
    let expected = resolved.as_deref().unwrap_or(expected);
    // Keep anonymous record fields in source order while using the
    // consumer's layout for construction, including either side of equality.
    if matches!(expected, CoreType::Map(_)) {
        match expr {
            CoreExpr::Cast { expr, target_type }
                if matches!(target_type, CoreType::Map(_))
                    && super::super::expression::open_literal(expr, expected) =>
            {
                *target_type = expected.clone();
                return;
            }
            _ if super::super::expression::open_literal(expr, expected) => {
                super::super::aggregate_types::retain_record_layout(expr, expected);
                return;
            }
            _ => {}
        }
    }
    match expr {
        CoreExpr::Intrinsic(call)
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::TaskDone)
            ) =>
        {
            if let (Some(payload), [argument]) = (
                super::super::task_values::element(expected),
                call.args.as_mut_slice(),
            ) {
                specialize_expected_collection_new(argument, payload, functions, module);
                annotate_expected_structural_constructors(argument, payload);
            }
        }
        CoreExpr::Binary(_) if matches!(expected, CoreType::Binary | CoreType::String) => {
            let literal = std::mem::replace(expr, CoreExpr::Binary("\"\"".to_string()));
            *expr = CoreExpr::Cast {
                expr: Box::new(literal),
                target_type: expected.clone(),
            };
        }
        CoreExpr::Array(items) => {
            // Local function references may have no independent literal type.
            // Retain the checked element contract before closure lifting.
            let Some((length, element)) = super::super::collections::fixed_array(expected) else {
                return;
            };
            if length != items.len() || element.contains_dynamic_or_deferred() {
                return;
            }
            specialize_literal_elements(items, element, functions, module);
            *expr = array_literal(items, element.clone()).0;
        }
        CoreExpr::List(items) if let Some(element) = list_element(expected) => {
            specialize_literal_elements(items, element, functions, module);
            let list = std::mem::replace(expr, CoreExpr::List(Vec::new()));
            *expr = CoreExpr::Cast {
                expr: Box::new(list),
                target_type: expected.clone(),
            };
        }
        CoreExpr::ListCons { head, tail } if let Some(element) = list_element(expected) => {
            specialize_expected_collection_new(head, element, functions, module);
            annotate_expected_structural_constructors(head, element);
            // A record literal has no standalone native layout when its
            // fields come from a pattern. Retain the checked element type
            // before a recursive call lowers the head independently.
            if matches!(head.as_ref(), CoreExpr::Map(_))
                && matches!(element, CoreType::Map(_) | CoreType::Tuple(_))
            {
                let record = std::mem::replace(head.as_mut(), CoreExpr::Map(Vec::new()));
                **head = CoreExpr::Cast {
                    expr: Box::new(record),
                    target_type: element.clone(),
                };
            }
            specialize_expected_collection_new(tail, expected, functions, module);
        }
        CoreExpr::ListComprehension {
            expr: yielded,
            lift: None,
            ..
        } if let Some(element) = list_element(expected) => {
            specialize_expected_collection_new(yielded, element, functions, module);
            annotate_expected_structural_constructors(yielded, element);
        }
        CoreExpr::ConstructorCall {
            type_args: _,
            constructor,
            constructor_identity,
            args,
        } if is_std_list_constructor(constructor, constructor_identity.as_deref())
            && let Some(element) = list_element(expected) =>
        {
            for item in args {
                specialize_expected_collection_new(item, element, functions, module);
                annotate_expected_structural_constructors(item, element);
            }
        }
        CoreExpr::ConstructorCall {
            type_args: _,
            constructor,
            constructor_identity,
            args,
        } if matches!(expected, CoreType::Struct { name, fields }
            if fields.len() == args.len()
                && constructor_identity.as_deref().map_or_else(
                    || constructor == name || format!("{module}.{constructor}") == *name,
                    |identity| identity == name || format!("{module}.{identity}") == *name)) =>
        {
            if let CoreType::Struct { fields, .. } = expected {
                // Specialize before call composition lifts earlier arguments
                // into locals across a later suspending constructor argument.
                for (argument, field) in args.iter_mut().zip(fields.iter()) {
                    specialize_expected_collection_new(argument, &field.ty, functions, module);
                    annotate_expected_structural_constructors(argument, &field.ty);
                }
            }
        }
        CoreExpr::ConstructorCall {
            constructor, args, ..
        } => {
            let name = constructor.rsplit('.').next().unwrap_or(constructor);
            if let Some((_, _, fields)) =
                super::super::constructors::structural_constructor_fields(name, expected)
            {
                if fields.len() == args.len() {
                    for (argument, (_, field)) in args.iter_mut().zip(fields) {
                        specialize_expected_collection_new(argument, &field, functions, module);
                        annotate_expected_structural_constructors(argument, &field);
                    }
                }
            }
        }
        CoreExpr::Tuple(items) => {
            let element_types = contextual_tuple_elements(items, expected);
            if let Some(element_types) = element_types {
                for (item, element) in items.iter_mut().zip(element_types) {
                    specialize_expected_collection_new(item, element, functions, module);
                    annotate_expected_structural_constructors(item, element);
                }
                let tuple = std::mem::replace(expr, CoreExpr::Tuple(Vec::new()));
                *expr = CoreExpr::Cast {
                    expr: Box::new(tuple),
                    target_type: expected.clone(),
                };
            }
        }
        CoreExpr::Call {
            function,
            args,
            type_args,
        } => {
            if let Some(signature) = function_signature(functions, module, function, args.len()) {
                contextualize_call_arguments(
                    args, type_args, signature, expected, functions, module,
                );
                super::super::empty_list_values::coerce(expr, &signature.result, expected);
            }
        }
        CoreExpr::RemoteCall {
            module: owner,
            function,
            args,
            type_args,
        } => {
            if let Some(signature) = function_signature(functions, owner, function, args.len()) {
                contextualize_call_arguments(
                    args, type_args, signature, expected, functions, module,
                );
                super::super::empty_list_values::coerce(expr, &signature.result, expected);
            }
        }
        CoreExpr::Intrinsic(call) => match call.id {
            CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapNew)
                if map_elements(expected).is_some() =>
            {
                call.return_type = expected.clone();
            }
            CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListNew)
                if list_element(expected).is_some() =>
            {
                call.return_type = expected.clone();
            }
            CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::SetNew)
                if set_element(expected).is_some() =>
            {
                call.return_type = expected.clone();
            }
            CoreIntrinsicId::Primitive(ref id) if list_result_element(id, expected).is_some() => {
                // Source signatures retain distinctions such as String vs Binary.
                call.return_type = expected.clone();
            }
            _ => {}
        },
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                if let Some(expected_field) =
                    named_field_type_with_nominals(expected, &field.key, functions, module)
                {
                    specialize_expected_collection_new(
                        &mut field.value,
                        &expected_field,
                        functions,
                        module,
                    );
                    annotate_expected_structural_constructors(&mut field.value, &expected_field);
                }
            }
        }
        CoreExpr::Cast { expr, target_type } => {
            if matches!(
                expected,
                CoreType::List(_)
                    | CoreType::Apply { .. }
                    | CoreType::Tuple(_)
                    | CoreType::Union(_)
            ) || (matches!(expected, CoreType::String | CoreType::Binary)
                && contextual_text_literal(expr))
            {
                // Fields need the instantiated layout, but the enclosing cast
                // still identifies its owner for generic call specialization.
                // Never infer an owner from a matching layout alone.
                let retains_owner = matches!(target_type, CoreType::Apply { .. })
                    && nominal_type(functions, module, target_type).as_deref() == Some(expected);
                if !retains_owner {
                    *target_type = expected.clone();
                }
            }
            specialize_cast_input(expr, expected, functions, module);
            // This pass runs before and after instantiation. Reapplying the
            // same checked context must not grow a stack of identical casts.
            while matches!(expr.as_ref(), CoreExpr::Cast { target_type: inner, .. } if inner == target_type)
            {
                let CoreExpr::Cast { expr: inner, .. } =
                    std::mem::replace(expr.as_mut(), CoreExpr::Atom("Unit".to_string()))
                else {
                    unreachable!("matched cast")
                };
                *expr = inner;
            }
        }
        CoreExpr::Lam { body, .. } => {
            if let CoreType::Arrow { return_type, .. } = expected {
                specialize_expected_collection_new(body, return_type, functions, module);
                annotate_expected_structural_constructors(body, return_type);
            }
        }
        CoreExpr::Let { bindings, body } => {
            specialize_expected_collection_new(body, expected, functions, module);
            if let Some(producer @ CoreExpr::Intrinsic(_)) = bound_producer(bindings, body) {
                specialize_expected_collection_new(producer, expected, functions, module);
            }
            seed_list_head(bindings, body, expected, functions, module);
            seed_list_builders(bindings, body, expected, functions, module);
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                specialize_expected_collection_new(&mut clause.body, expected, functions, module);
            }
        }
        CoreExpr::Case { clauses, .. } => {
            for clause in clauses {
                specialize_expected_collection_new(&mut clause.body, expected, functions, module);
            }
        }
        _ => {}
    }
}

/// Text literals can be materialized directly in their checked String/Binary
/// context. Existing values must retain their representation instead.
fn contextual_text_literal(expr: &CoreExpr) -> bool {
    match expr {
        CoreExpr::Binary(_) => true,
        CoreExpr::Cast {
            expr,
            target_type: CoreType::String | CoreType::Binary,
        } => contextual_text_literal(expr),
        _ => false,
    }
}

#[cfg(test)]
#[path = "expected_new_test.rs"]
mod tests;

/// A call taking both A and List[A] can start with a nullary alternative
/// and later receive a payload. Work from the consumer back to each fresh
/// producer before forward inference selects a narrower storage layout.
fn list_builder(signature: &FunctionSignature) -> bool {
    let Some(element @ CoreType::Named(name)) = list_element(&signature.result) else {
        return false;
    };
    signature.generic_params.len() == 1
        && signature.generic_params.contains(name)
        && signature.params.contains(element)
        && signature.params.contains(&signature.result)
}

fn union_list(ty: &CoreType) -> bool {
    match list_element(ty) {
        Some(CoreType::Union(arms)) => arms.len() > 1,
        Some(CoreType::Apply { constructor, args }) => {
            standard_abi::option(constructor) && args.len() == 1
        }
        _ => false,
    }
}

fn bound_producer<'a>(
    bindings: &'a mut [CoreLetBinding],
    value: &CoreExpr,
) -> Option<&'a mut CoreExpr> {
    let index = super::super::expression::free_variable_analysis::result_binding(bindings, value)?;
    Some(&mut bindings[index].value)
}

/// A stored branch can infer only a subset of a union. Materialize its
/// constructors in the declared list element layout before lowering the let.
/// Stop at the nearest binder, including destructuring that shadows a local.
fn seed_list_head(
    bindings: &mut [CoreLetBinding],
    body: &CoreExpr,
    expected: &CoreType,
    functions: &FunctionTypes,
    module: &str,
) {
    let CoreExpr::ListCons { head, .. } = body else {
        return;
    };
    let Some(element) = list_element(expected).filter(|_| union_list(expected)) else {
        return;
    };
    if let Some(producer @ (CoreExpr::Case { .. } | CoreExpr::If { .. })) =
        bound_producer(bindings, head)
    {
        specialize_expected_collection_new(producer, element, functions, module);
        annotate_expected_structural_constructors(producer, element);
    }
}

fn seed_list_builders(
    bindings: &mut [CoreLetBinding],
    body: &CoreExpr,
    expected: &CoreType,
    functions: &FunctionTypes,
    module: &str,
) {
    for index in (0..bindings.len()).rev() {
        let binding = &bindings[index];
        let CorePattern::Var(name) = &binding.pattern else {
            continue;
        };
        let signature = match &binding.value {
            CoreExpr::Call {
                function,
                args,
                type_args,
            } if type_args.is_empty() => {
                function_signature(functions, module, function, args.len())
            }
            CoreExpr::RemoteCall {
                module: owner,
                function,
                args,
                type_args,
            } if type_args.is_empty() => function_signature(functions, owner, function, args.len()),
            _ => continue,
        };
        if !signature.is_some_and(list_builder) {
            continue;
        }
        let context =
            if index + 1 == bindings.len() && matches!(body, CoreExpr::Var(v) if v == name) {
                Some(expected.clone())
            } else {
                empty_mutation::infer_binding_use(
                    binding,
                    &bindings[index + 1..],
                    body,
                    &HashMap::new(),
                    functions,
                    module,
                )
            };
        if let Some(domain) = context.filter(union_list) {
            specialize_expected_collection_new(
                &mut bindings[index].value,
                &domain,
                functions,
                module,
            );
        }
    }
}

fn contextualize_call_arguments(
    args: &mut [CoreExpr],
    type_args: &mut Vec<CoreType>,
    signature: &FunctionSignature,
    expected: &CoreType,
    functions: &FunctionTypes,
    module: &str,
) {
    let mut values = HashMap::new();
    if !match_context_type(
        &signature.result,
        expected,
        &signature.generic_params,
        &mut values,
    ) {
        return;
    }
    // Return-only parameters have no runtime argument witness. Retain their
    // checked context in declaration order, including symbolic contexts that
    // are made concrete when an enclosing generic function is instantiated.
    let return_only = signature.generic_params.iter().any(|parameter| {
        !signature.params.iter().any(|ty| {
            super::super::generic_specialization::contains_generic_parameter(
                ty,
                std::slice::from_ref(parameter),
            )
        })
    });
    // Argument-inferable parameters must be solved from their argument values,
    // not from still-symbolic parameter names in an enclosing callee signature.
    let shared_list_domain = union_list(expected) && list_builder(signature);
    if type_args.is_empty() && (return_only || shared_list_domain) {
        if let Some(inferred) = signature
            .generic_params
            .iter()
            .map(|name| values.get(name).cloned())
            .collect::<Option<Vec<_>>>()
        {
            *type_args = inferred;
        }
    }
    for (argument, parameter) in args.iter_mut().zip(&signature.params) {
        // A result type can determine only some of the callee's binders.
        // Leave argument-only binders to specialization. Copying one into an
        // empty tail would turn its symbolic name into a runtime layout.
        if super::super::generic_specialization::contains_unbound_parameter(
            parameter,
            &signature.generic_params,
            &values,
        ) {
            continue;
        }
        // Instantiate callback signatures in the callee's scope before
        // annotating lambda returns. An outer T can denote just one field
        // of the tuple bound to the callee's T.
        let parameter = super::super::generic_specialization::substitute(
            parameter,
            &signature.generic_params,
            &values,
        );
        specialize_expected_collection_new(argument, &parameter, functions, module);
        annotate_expected_structural_constructors(argument, &parameter);
    }
}

pub(in crate::compiler::native_ir) fn contextual_tuple_elements<'a>(
    items: &[CoreExpr],
    expected: &'a CoreType,
) -> Option<Vec<&'a CoreType>> {
    let elements = match expected {
        CoreType::Tuple(elements) if elements.len() == items.len() => elements,
        CoreType::Apply { .. } => {
            let [CoreExpr::Atom(tag), _] = items else {
                return None;
            };
            let payload = super::super::collection_values::applied_variant_payload(expected, tag)?;
            return Some(vec![&CoreType::Atom, payload]);
        }
        CoreType::Union(variants) => {
            let CoreExpr::Atom(tag) = items.first()? else {
                return None;
            };
            variants.iter().find_map(|variant| {
                let CoreType::Tuple(elements) = variant else {
                    return None;
                };
                matches!(
                    elements.first().map(tuple_element_type),
                    Some(CoreType::AtomLiteral(candidate)) if candidate == tag
                )
                .then_some(elements)
            })?
        }
        _ => return None,
    };
    Some(elements.iter().map(tuple_element_type).collect())
}

fn tuple_element_type(element: &crate::terlan_typeck::CoreTupleTypeElem) -> &CoreType {
    match element {
        crate::terlan_typeck::CoreTupleTypeElem::Type(ty)
        | crate::terlan_typeck::CoreTupleTypeElem::Field { ty, .. } => ty,
    }
}

fn match_context_type(
    template: &CoreType,
    concrete: &CoreType,
    generic_params: &[String],
    values: &mut HashMap<String, CoreType>,
) -> bool {
    if let CoreType::Named(name) = template {
        if generic_params.contains(name) {
            return values.get(name).is_none_or(|prior| prior == concrete) && {
                values.insert(name.clone(), concrete.clone());
                true
            };
        }
    }
    match (template, concrete) {
        (CoreType::List(left), CoreType::List(right)) => {
            match_context_type(left, right, generic_params, values)
        }
        (CoreType::Union(left), CoreType::Union(right)) if left.len() == right.len() => left
            .iter()
            .zip(right)
            .all(|(left, right)| match_context_type(left, right, generic_params, values)),
        (
            CoreType::Apply {
                constructor: left,
                args: left_args,
            },
            CoreType::Apply {
                constructor: right,
                args: right_args,
            },
        ) if left.rsplit('.').next() == right.rsplit('.').next()
            && left_args.len() == right_args.len() =>
        {
            left_args
                .iter()
                .zip(right_args)
                .all(|(left, right)| match_context_type(left, right, generic_params, values))
        }
        (CoreType::Tuple(left), CoreType::Tuple(right)) if left.len() == right.len() => {
            left.iter().zip(right).all(|(left, right)| {
                match_context_type(
                    tuple_element_type(left),
                    tuple_element_type(right),
                    generic_params,
                    values,
                )
            })
        }
        _ => template == concrete,
    }
}

/// Index possible reads once instead of searching the entire remaining block
/// for every discarded result. A hit is only a filter. Use inference still
/// checks shadowing and the actual consumer's parameter.
fn used_later(bindings: &[CoreLetBinding], body: &CoreExpr) -> Vec<bool> {
    fn reads<'a>(expr: &'a CoreExpr, names: &mut HashSet<&'a str>) {
        super::super::application::dynamic_targets::walk_while(expr, &mut |node| {
            if let CoreExpr::Var(name) = node {
                names.insert(name);
            }
            true
        });
    }
    let mut used = vec![false; bindings.len()];
    let mut names = HashSet::new();
    reads(body, &mut names);
    for (index, binding) in bindings.iter().enumerate().rev() {
        if let CorePattern::Var(name) = &binding.pattern {
            used[index] = names.contains(name.as_str());
        }
        if index != 0 {
            reads(&binding.value, &mut names);
        }
    }
    used
}

fn contextualize_binding(
    bindings: &mut [CoreLetBinding],
    body: &CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) {
    let Some((binding, later)) = bindings.split_first_mut() else {
        return;
    };
    let Some(inferred) =
        empty_mutation::infer_binding_use(binding, later, body, variables, functions, module)
    else {
        return;
    };
    let value = &mut binding.value;
    // Anonymous fields need their contextual layout. A named
    // producer owns its instantiation. A later consumer may
    // require a different transfer layout for the same record.
    if matches!(value, CoreExpr::Map(_)) {
        super::super::aggregate_types::retain_record_layout(value, &inferred);
    }
    specialize_expected_collection_new(value, &inferred, functions, module);
    annotate_expected_structural_constructors(value, &inferred);
}

/// Infer contextual inputs and specialize each initializer in a single
/// lexical pass. The next binding sees the real persistent receiver update.
pub(super) fn specialize_collection_new_bindings(
    bindings: &mut Vec<CoreLetBinding>,
    body: &CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> HashMap<String, CoreType> {
    let used = used_later(bindings, body);
    let mut variables = variables.clone();
    let mut index = 0;
    for needs_context in used {
        if needs_context {
            contextualize_binding(&mut bindings[index..], body, &variables, functions, module);
        }
        let binding = &mut bindings[index];
        let unit_result_pattern = functionalize_collection_receiver_binding(binding, &variables);
        let ty = specialize_expr(&mut binding.value, &variables, functions, module);
        // Keep the product witness only for a stored tuple. Destructuring
        // patterns consume the individual fields directly.
        if let (CorePattern::Var(_), CoreExpr::Tuple(_), Some(layout @ CoreType::Tuple(_))) =
            (&binding.pattern, &binding.value, &ty)
        {
            super::super::aggregate_types::retain_literal_layout(&mut binding.value, layout);
        }
        replace_binding_type(
            &binding.pattern,
            ty.as_ref(),
            &mut variables,
            functions,
            module,
        );
        index += 1;
        if let Some(pattern) = unit_result_pattern {
            let mut value = CoreExpr::Atom("Unit".into());
            let ty = specialize_expr(&mut value, &variables, functions, module);
            replace_binding_type(&pattern, ty.as_ref(), &mut variables, functions, module);
            bindings.insert(index, CoreLetBinding { pattern, value });
            index += 1;
        }
    }
    variables
}

fn list_contains_local(value: &CoreExpr, name: &str) -> bool {
    match value {
        CoreExpr::Cast { expr, .. } => list_contains_local(expr, name),
        CoreExpr::List(items) => items
            .iter()
            .any(|item| matches!(item, CoreExpr::Var(local) if local == name)),
        _ => false,
    }
}

fn expected_call_argument_type(
    name: &str,
    record: bool,
    expr: &CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    let (owner, function, args, type_args) = match expr {
        CoreExpr::Call {
            function,
            args,
            type_args,
        } => (None, function, args, type_args),
        CoreExpr::RemoteCall {
            module: owner,
            function,
            args,
            type_args,
        } => (Some(owner), function, args, type_args),
        CoreExpr::Cast { expr, .. } => {
            return expected_call_argument_type(name, record, expr, variables, functions, module);
        }
        _ => return None,
    };
    // A use search crosses unrelated calls. Avoid resolving providers until
    // an argument could actually supply a witness for the requested binding.
    if !args.iter().any(|argument| {
        matches!(argument, CoreExpr::Var(local) if local == name)
            || (record && list_contains_local(argument, name))
    }) {
        return None;
    }
    let signature = match owner {
        Some(owner) => functions.get(&(owner.clone(), function.clone(), args.len())),
        None => function_signature(functions, module, function, args.len()),
    }?;
    let mut argument_types = None;
    args.iter()
        .zip(&signature.params)
        .find_map(|(argument, expected)| {
            let element = record && list_contains_local(argument, name);
            if !element && !matches!(argument, CoreExpr::Var(argument) if argument == name) {
                return None;
            }
            // Only a matching generic parameter needs sibling witnesses.
            // Computing them eagerly recursively specialized unrelated calls.
            let expected = if super::super::generic_specialization::contains_generic_parameter(
                expected,
                &signature.generic_params,
            ) {
                let argument_types = argument_types.get_or_insert_with(|| {
                    args.iter()
                        .map(|argument| {
                            // The fresh binding has no witness yet. Other arguments and explicit
                            // type arguments determine its instantiated parameter using the same
                            // unifier as call-result inference.
                            if matches!(argument, CoreExpr::Var(argument) if argument == name) {
                                None
                            } else {
                                specialize_expr(&mut argument.clone(), variables, functions, module)
                            }
                        })
                        .collect::<Vec<_>>()
                });
                let mut parameter_signature = signature.clone();
                parameter_signature.result = expected.clone();
                instantiated_result_type(&parameter_signature, type_args, argument_types)?
            } else {
                expected.clone()
            };
            let expected = if element {
                let field = list_element(&expected)?;
                if !matches!(field, CoreType::Map(_)) {
                    return None;
                }
                field.clone()
            } else {
                expected
            };
            (!super::super::generic_specialization::contains_generic_parameter(
                &expected,
                &signature.generic_params,
            ))
            .then_some(expected)
        })
}
