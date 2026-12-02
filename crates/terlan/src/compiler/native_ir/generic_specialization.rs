//! Bounded application-wide monomorphization of CoreIR generic helpers.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::terlan_typeck::{
    CoreExpr, CoreFunction, CoreModule, CorePattern, CoreTupleTypeElem, CoreType,
};

const MAX_GENERIC_SPECIALIZATIONS: usize = 128;

mod record_forwarding;
use record_forwarding::inline_record_forwarder;
mod constructor_projection;
pub(super) use constructor_projection::{
    constructor_arguments, constructor_factory, constructor_result, map_constructor_instance,
};

#[path = "generic_specialization/constructor_signatures.rs"]
mod constructor_signatures;
mod contextual_result;
#[cfg(test)]
#[path = "generic_specialization/generic_field_receiver_test.rs"]
mod generic_field_receiver_test;
#[path = "generic_specialization/generic_unification.rs"]
mod generic_unification;
#[path = "generic_specialization/inference.rs"]
mod inference;
#[path = "generic_specialization/nominal_parameters.rs"]
mod nominal_parameters;
#[path = "generic_specialization/pattern_types.rs"]
mod pattern_types;
#[path = "generic_specialization/primitive_receivers.rs"]
mod primitive_receivers;
mod templates;
mod type_relation;
#[path = "generic_specialization/type_substitution.rs"]
mod type_substitution;
pub(super) use generic_unification::substitute;
pub(super) use generic_unification::unify;
pub(super) use inference::contains_implicit_generic_type;
pub(super) use inference::infer_type;
use inference::{
    common_concrete_parameter_types, const_method_widened_fields, infer_generic_argument_types,
    needs_contextual_type,
};
use nominal_parameters::collect_conformances;
pub(super) use nominal_parameters::{
    collect_implicit_generic_params, contains_generic_parameter, generic_parameters,
    generic_parameters_with_nominals, inherited_nominal_parameters, nominal_parameter_catalog,
};
use pattern_types::bind_pattern_types_with_templates;
pub(super) use pattern_types::{bind_pattern_types, lambda_type_scope, structural_tuple_variant};
pub(super) use templates::{
    computed_type_projection, declared_record_field_type, declared_value_type, indexed_union,
    projection_field, projection_type, record_index_key_with, record_key_literal,
    record_key_parameter, refine_record_field_bound, CallableTemplates,
};
use type_relation::contextual_type_specializes;
use type_substitution::substitute_function_types;

#[path = "generic_specialization/module.rs"]
mod module;
use module::specialize_core;

pub(super) fn specialize_application_generics_with_budget(
    cores: &mut [CoreModule],
    budget: &mut super::specialization_budget::SpecializationBudget,
) -> Result<(), String> {
    specialize_application_generics(cores, budget, false)
}

pub(super) fn specialize_application_generics_retaining_templates_with_budget(
    cores: &mut [CoreModule],
    budget: &mut super::specialization_budget::SpecializationBudget,
) -> Result<(), String> {
    specialize_application_generics(cores, budget, true)
}

fn specialize_application_generics(
    cores: &mut [CoreModule],
    budget: &mut super::specialization_budget::SpecializationBudget,
    retain_generic_templates: bool,
) -> Result<(), String> {
    materialize_nominal_parameters(cores);
    let templates = application_callable_templates(cores);
    if templates.functions.is_empty() {
        return Ok(());
    }
    for core in cores.iter_mut() {
        specialize_core(core, &templates, budget, retain_generic_templates)?;
    }
    Ok(())
}

/// Builds the checked application-wide callable catalog used by contextual
/// Core expression inference before and during generic specialization.
pub(super) fn application_callable_templates(cores: &[CoreModule]) -> CallableTemplates {
    let mut templates = CallableTemplates::new(cores);
    constructor_signatures::collect(cores, &mut templates);
    for core in cores {
        let local = core
            .functions
            .iter()
            .map(|function| (function.name.clone(), function.arity))
            .collect::<HashSet<_>>();
        for function in &core.functions {
            let mut template = function.clone();
            qualify_local_calls(&mut template, &core.module, &local);
            template.name = format!("{}.{}", core.module, function.name);
            templates
                .functions
                .entry((template.name.clone(), function.arity))
                .or_default()
                .push(template);
        }
    }
    templates
}

/// Persists receiver-owned nominal parameters before transparent aliases erase
/// the receiver's declaration identity.
///
/// A method such as `(keys: Gen[K]) map_of[V](values: Gen[V])` owns `K`
/// through `Gen` and declares `V` directly. Once `Gen[K]` expands to its tuple
/// storage, later specialization can no longer recover that ownership from the
/// parameter type. Materializing both parameters while the nominal receiver is
/// still present keeps receiver and qualified-call inference equivalent.
pub(in crate::compiler::native_ir) fn materialize_nominal_parameters(cores: &mut [CoreModule]) {
    let nominal_parameters = nominal_parameter_catalog(cores);
    for core in cores.iter_mut() {
        let mut scoped_parameters = nominal_parameters.clone();
        for declaration in &core.types {
            if !declaration.params.is_empty() {
                scoped_parameters.insert(declaration.name.clone(), declaration.parameter_names());
            }
        }
        for function in &mut core.functions {
            function.generic_params =
                generic_parameters_with_nominals(function, &scoped_parameters);
        }
    }
}

fn rewrite_expr(
    expr: &mut CoreExpr,
    variables: &HashMap<String, CoreType>,
    templates: &CallableTemplates,
    cache: &mut BTreeMap<(String, Vec<String>), String>,
    generated: &mut Vec<CoreFunction>,
    module: &str,
    budget: &mut super::specialization_budget::SpecializationBudget,
) -> Result<(), String> {
    if let CoreExpr::RemoteCall {
        type_args,
        module: receiver_module,
        function,
        args,
    } = expr
    {
        if receiver_module == "__receiver__" {
            let receiver_type = args
                .first()
                .and_then(|receiver| infer_type(receiver, variables, templates, module));
            let intrinsic = receiver_type
                .as_ref()
                .and_then(|receiver| {
                    super::collection_intrinsic_specialization::receiver_intrinsics::typed_receiver_intrinsic(
                        receiver,
                        function,
                        args.len(),
                    )
                });
            if let Some((intrinsic, return_type)) = intrinsic {
                for argument in args.iter_mut() {
                    rewrite_expr(
                        argument, variables, templates, cache, generated, module, budget,
                    )?;
                }
                *expr = primitive_receivers::intrinsic(intrinsic, std::mem::take(args));
                if let CoreExpr::Intrinsic(call) = expr {
                    call.return_type = return_type;
                }
                return Ok(());
            }
            let Some(function) = receiver_type.as_ref().and_then(|receiver| {
                templates.receiver_callable(function, args.len(), receiver, module)
            }) else {
                // A receiver call is not an unqualified free call. Nested
                // control flow can postpone its concrete receiver type until
                // later application normalization; preserve the marker so a
                // same-named local method cannot capture it in the meantime.
                for argument in args.iter_mut() {
                    rewrite_expr(
                        argument, variables, templates, cache, generated, module, budget,
                    )?;
                }
                return Ok(());
            };
            let args = std::mem::take(args);
            *expr = CoreExpr::Call {
                type_args: std::mem::take(type_args),
                function,
                args,
            };
            return rewrite_expr(expr, variables, templates, cache, generated, module, budget);
        }
    }
    if let CoreExpr::Call { function, args, .. } = expr {
        if matches!(variables.get(function), Some(CoreType::Arrow { .. })) {
            let callee = function.clone();
            for argument in args.iter_mut() {
                rewrite_expr(
                    argument, variables, templates, cache, generated, module, budget,
                )?;
            }
            let arguments = std::mem::take(args);
            *expr = CoreExpr::FunctionCall {
                callee: Box::new(CoreExpr::Var(callee)),
                args: arguments,
            };
            return Ok(());
        }
    }
    match expr {
        CoreExpr::Call {
            type_args,
            function,
            args,
        } => {
            if let Some(resolved) = inference::qualified_trait_callable(
                function, args, type_args, variables, templates, module,
            ) {
                *function = resolved;
            }
            let contextual_parameters = callable_templates(templates, module, function, args.len())
                .and_then(common_concrete_parameter_types);
            if let Some(parameter_types) = contextual_parameters {
                for (argument, expected) in args.iter_mut().zip(parameter_types) {
                    if matches!(expected, CoreType::List(_)) {
                        if let Some(actual) = infer_type(argument, variables, templates, module) {
                            super::empty_list_values::coerce(argument, &actual, &expected);
                        }
                    }
                    apply_contextual_argument_type(argument, &expected);
                }
            }
            let template = generic_template(templates, module, function, args.len());
            let argument_types = template
                .map(|template| {
                    infer_generic_argument_types(
                        template, args, type_args, variables, templates, module,
                    )
                })
                .transpose()?;
            if let (Some(template), Some(argument_types)) = (template, &argument_types) {
                for ((argument, expected), parameter) in
                    args.iter_mut().zip(argument_types).zip(&template.params)
                {
                    if parameter
                        .core_ty
                        .as_ref()
                        .is_some_and(|ty| const_method_widened_fields(template, ty).is_some())
                    {
                        materialize_const_literal_tuples(argument, expected);
                    }
                    apply_contextual_argument_type(argument, expected);
                }
            }
            for (index, arg) in args.iter_mut().enumerate() {
                if let (
                    CoreExpr::Var(function),
                    Some(CoreType::Arrow {
                        params: parameter_types,
                        ..
                    }),
                ) = (
                    &*arg,
                    argument_types.as_ref().and_then(|types| types.get(index)),
                ) {
                    if !variables.contains_key(function) {
                        let function = function.clone();
                        let parameters = (0..parameter_types.len())
                            .map(|parameter| format!("$native_named_callback_{index}_{parameter}"))
                            .collect::<Vec<_>>();
                        *arg = CoreExpr::Lam {
                            parameter_types: parameter_types.iter().cloned().map(Some).collect(),
                            params: parameters.iter().cloned().map(CorePattern::Var).collect(),
                            body: Box::new(CoreExpr::Call {
                                type_args: Vec::new(),
                                function,
                                args: parameters.into_iter().map(CoreExpr::Var).collect(),
                            }),
                        };
                    }
                }
                if let (
                    CoreExpr::Lam { params, body, .. },
                    Some(CoreType::Arrow {
                        params: parameter_types,
                        ..
                    }),
                ) = (
                    &mut *arg,
                    argument_types.as_ref().and_then(|types| types.get(index)),
                ) {
                    let mut locals = variables.clone();
                    for (pattern, ty) in params.iter().zip(parameter_types) {
                        bind_pattern_types_with_templates(
                            pattern,
                            ty,
                            &mut locals,
                            templates,
                            module,
                        );
                    }
                    rewrite_expr(body, &locals, templates, cache, generated, module, budget)?;
                } else {
                    rewrite_expr(arg, variables, templates, cache, generated, module, budget)?;
                }
            }
            let Some(template) = template else {
                if !type_args.is_empty() {
                    return Err(format!(
                        "error[native_ir.generic_target]: `{function}` has no generic template"
                    ));
                }
                return Ok(());
            };
            let argument_types = argument_types.expect("generic template has argument types");
            let mut substitution = inference::explicit_type_bindings(template, type_args)?;
            for (parameter, argument) in template.params.iter().zip(&argument_types) {
                unify(
                    parameter.core_ty.as_ref().ok_or_else(|| {
                        "error[native_ir.generic_signature]: generic parameter type is absent"
                            .to_string()
                    })?,
                    argument,
                    &template.generic_params,
                    &mut substitution,
                )?;
            }
            // Some declaration parameters occur only in a trait bound and the
            // result type. Recover those witnesses again in the substitution
            // used to build the specialization; argument inference maintains
            // its own temporary substitution and cannot transfer them here.
            templates.refine_generic_bounds(template, &mut substitution);
            // A zero-argument source constructor can have return-only type
            // parameters. Checked consumer contexts have already supplied any
            // witnesses; the remaining uninhabited slots use Never.
            if template.params.is_empty() && template.name.contains(".$constructor_call_") {
                for name in &template.generic_params {
                    substitution.entry(name.clone()).or_insert(CoreType::Never);
                }
            }
            // Arguments use the instantiated declaration's ABI, not the
            // narrower literal type used to infer its parameters. In
            // particular Ok/Err literals must carry the same union layout as
            // their callee even when the unused variant has no type witness.
            for ((argument, parameter), actual) in
                args.iter_mut().zip(&template.params).zip(&argument_types)
            {
                let expected = substitute(
                    parameter
                        .core_ty
                        .as_ref()
                        .expect("validated generic signature"),
                    &template.generic_params,
                    &substitution,
                );
                super::empty_list_values::coerce(argument, actual, &expected);
                apply_contextual_argument_type(argument, &expected);
            }
            let key = (
                template.name.clone(),
                argument_types
                    .iter()
                    .map(CoreType::contract_text)
                    .chain(template.generic_params.iter().map(|name| {
                        let ty = substitute(
                            &CoreType::Named(name.clone()),
                            &template.generic_params,
                            &substitution,
                        );
                        format!("type:{}", ty.contract_text())
                    }))
                    .collect(),
            );
            if let Some(inlined) = inline_record_forwarder(template, args) {
                *expr = inlined;
                return Ok(());
            }
            if let Some(name) = cache.get(&key) {
                *function = name.clone();
                type_args.clear();
                return Ok(());
            }
            if cache.len() >= MAX_GENERIC_SPECIALIZATIONS {
                return Err(format!(
                    "error[native_ir.generic_budget]: module exceeds {MAX_GENERIC_SPECIALIZATIONS} generic specializations"
                ));
            }
            budget.reserve(
                super::specialization_budget::SpecializationKind::Generic,
                module,
                1,
            )?;
            let name = format!("$aot_generic_{}_{}", template.name, cache.len());
            cache.insert(key, name.clone());
            let mut specialized = template.clone();
            specialized.name = name.clone();
            specialized.public = false;
            specialized.generic_params.clear();
            specialized.generic_bounds.clear();
            for parameter in &mut specialized.params {
                let ty = substitute(
                    parameter.core_ty.as_ref().ok_or_else(|| {
                        "error[native_ir.generic_signature]: generic parameter type is absent"
                            .to_string()
                    })?,
                    &template.generic_params,
                    &substitution,
                );
                parameter.ty = ty.contract_text();
                parameter.core_ty = Some(ty);
            }
            let result = substitute(
                specialized.core_return_type.as_ref().ok_or_else(|| {
                    "error[native_ir.generic_signature]: generic result type is absent".to_string()
                })?,
                &template.generic_params,
                &substitution,
            );
            specialized.return_type = result.contract_text();
            specialized.core_return_type = Some(result);
            substitute_function_types(&mut specialized, &template.generic_params, &substitution);
            generated.push(specialized);
            *function = name;
            type_args.clear();
        }
        CoreExpr::ConstructorCall { args, .. } => {
            for arg in args {
                rewrite_expr(arg, variables, templates, cache, generated, module, budget)?;
            }
            if let Some(target_type) = infer_type(expr, variables, templates, module) {
                let constructor = std::mem::replace(expr, CoreExpr::Atom("Unit".to_string()));
                *expr = CoreExpr::Cast {
                    expr: Box::new(constructor),
                    target_type,
                };
            }
        }
        CoreExpr::RemoteCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => {
            for arg in args {
                rewrite_expr(arg, variables, templates, cache, generated, module, budget)?;
            }
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. }
        | CoreExpr::FunctionCall {
            callee: receiver,
            args,
        } => {
            rewrite_expr(
                receiver, variables, templates, cache, generated, module, budget,
            )?;
            for arg in args {
                rewrite_expr(arg, variables, templates, cache, generated, module, budget)?;
            }
        }
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            for item in items {
                rewrite_expr(item, variables, templates, cache, generated, module, budget)?;
            }
        }
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } if matches!(operator.as_str(), "==" | "!=") => {
            let mut left_type = infer_type(left, variables, templates, module);
            let mut right_type = if matches!(left.as_ref(), CoreExpr::Map(_))
                && matches!(right.as_ref(), CoreExpr::Map(_))
            {
                // Literal records share a checked comparison layout; source
                // field order remains an evaluation order, not type identity.
                left_type.clone()
            } else {
                infer_type(right, variables, templates, module)
            };
            if let (Some(concrete), Some(symbolic)) = (&left_type, &right_type) {
                if contextual_type_specializes(symbolic, concrete) {
                    contextual_result::seed(right, concrete, variables, templates, module);
                    right_type = Some(concrete.clone());
                } else if contextual_type_specializes(concrete, symbolic) {
                    contextual_result::seed(left, symbolic, variables, templates, module);
                    left_type = Some(symbolic.clone());
                }
            }
            for (operand, ty) in [(left, left_type), (right, right_type)] {
                // Preserve aggregate operand schemas before calls receive
                // specialized names. Equality returns Bool, so its enclosing
                // result cannot supply the literals' managed layouts later.
                rewrite_expr(
                    operand, variables, templates, cache, generated, module, budget,
                )?;
                if let Some(ty) = ty.filter(|ty| !contains_implicit_generic_type(ty)) {
                    apply_contextual_argument_type(operand, &ty);
                }
            }
        }
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } if matches!(operator.as_str(), "<" | "<=" | ">" | ">=")
            && infer_type(left, variables, templates, module) == Some(CoreType::String)
            && infer_type(right, variables, templates, module) == Some(CoreType::String) =>
        {
            rewrite_expr(left, variables, templates, cache, generated, module, budget)?;
            rewrite_expr(
                right, variables, templates, cache, generated, module, budget,
            )?;
            *expr = primitive_receivers::string_ordering(operator, *left.clone(), *right.clone());
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        }
        | CoreExpr::BinaryOp {
            left: head,
            right: tail,
            ..
        } => {
            rewrite_expr(head, variables, templates, cache, generated, module, budget)?;
            rewrite_expr(tail, variables, templates, cache, generated, module, budget)?;
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                rewrite_expr(
                    &mut field.value,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                rewrite_expr(
                    &mut field.value,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            rewrite_expr(base, variables, templates, cache, generated, module, budget)?;
            for field in fields {
                rewrite_expr(
                    &mut field.value,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
        }
        CoreExpr::Cast {
            expr: base,
            target_type,
        } => {
            let generic_call_target = match base.as_ref() {
                CoreExpr::Call { function, args, .. } => {
                    generic_template(templates, module, function, args.len())
                        .filter(|template| {
                            contains_generic_parameter(target_type, &template.generic_params)
                        })
                        .and_then(|template| {
                            infer_type(base, variables, templates, module).filter(|inferred| {
                                !contains_generic_parameter(inferred, &template.generic_params)
                            })
                        })
                }
                _ => None,
            };
            contextual_result::seed(base, target_type, variables, templates, module);
            let concrete_target = generic_call_target.or_else(|| {
                contains_implicit_generic_type(target_type)
                    .then(|| infer_type(base, variables, templates, module))
                    .flatten()
            });
            rewrite_expr(base, variables, templates, cache, generated, module, budget)?;
            if let Some(concrete_target) = concrete_target {
                *target_type = concrete_target;
            }
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::UnaryOp { operand: base, .. } => {
            rewrite_expr(base, variables, templates, cache, generated, module, budget)?;
        }
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } => {
            let locals = lambda_type_scope(params, parameter_types, variables);
            rewrite_expr(body, &locals, templates, cache, generated, module, budget)?;
        }
        CoreExpr::Let { bindings, body } => {
            let mut locals = variables.clone();
            for binding in bindings {
                let binding_type_before = infer_type(&binding.value, &locals, templates, module);
                rewrite_expr(
                    &mut binding.value,
                    &locals,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
                // A specialized call is more authoritative than the open
                // result inferred before rewriting. Generic parameters may
                // have descriptive names such as `Handler`, so the legacy
                // single-letter heuristic cannot reliably identify them.
                let generated_type = match &binding.value {
                    CoreExpr::Call { function, .. } => generated
                        .iter()
                        .rev()
                        .find(|generated| generated.name == *function)
                        .and_then(|generated| generated.core_return_type.clone()),
                    _ => None,
                };
                let binding_type = generated_type
                    .or_else(|| infer_type(&binding.value, &locals, templates, module))
                    .or(binding_type_before);
                if let Some(ty) = binding_type {
                    if matches!(binding.value, CoreExpr::RecordConstruct { .. })
                        && matches!(ty, CoreType::Apply { .. })
                    {
                        apply_contextual_argument_type(&mut binding.value, &ty);
                    }
                    bind_pattern_types_with_templates(
                        &binding.pattern,
                        &ty,
                        &mut locals,
                        templates,
                        module,
                    );
                }
            }
            rewrite_expr(body, &locals, templates, cache, generated, module, budget)?;
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                rewrite_expr(
                    &mut clause.condition,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
                rewrite_expr(
                    &mut clause.body,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
        }
        CoreExpr::Case { scrutinee, clauses } => {
            let scrutinee_type_before = infer_type(scrutinee, variables, templates, module);
            rewrite_expr(
                scrutinee, variables, templates, cache, generated, module, budget,
            )?;
            // Rewritten generic calls carry their fully specialized result.
            // Prefer that result over inference from the original template:
            // descriptive parameters such as `Output` are not distinguishable
            // from nominal types by the legacy implicit-generic heuristic.
            let generated_type = match scrutinee.as_ref() {
                CoreExpr::Call { function, .. } => generated
                    .iter()
                    .rev()
                    .find(|generated| generated.name == *function)
                    .and_then(|generated| generated.core_return_type.clone()),
                _ => None,
            };
            let scrutinee_type = generated_type
                .or_else(|| {
                    infer_type(scrutinee, variables, templates, module)
                        .filter(|ty| !contains_implicit_generic_type(ty))
                })
                .or(scrutinee_type_before);
            if let Some(ty) = scrutinee_type
                .as_ref()
                .filter(|ty| !contains_implicit_generic_type(ty))
            {
                apply_contextual_argument_type(scrutinee, ty);
            }
            for clause in clauses {
                let mut locals = variables.clone();
                if let Some(scrutinee_type) = scrutinee_type.as_ref() {
                    bind_pattern_types_with_templates(
                        &clause.pattern,
                        scrutinee_type,
                        &mut locals,
                        templates,
                        module,
                    );
                }
                if let Some(guard) = &mut clause.guard {
                    rewrite_expr(guard, &locals, templates, cache, generated, module, budget)?;
                }
                rewrite_expr(
                    &mut clause.body,
                    &locals,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            rewrite_expr(body, variables, templates, cache, generated, module, budget)?;
            for clause in of_clauses.iter_mut().chain(catch_clauses) {
                if let Some(guard) = &mut clause.guard {
                    rewrite_expr(
                        guard, variables, templates, cache, generated, module, budget,
                    )?;
                }
                rewrite_expr(
                    &mut clause.body,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
            if let Some(after) = after_clause {
                rewrite_expr(
                    &mut after.trigger,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
                rewrite_expr(
                    &mut after.body,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            rewrite_expr(expr, variables, templates, cache, generated, module, budget)?;
            for generator in generators {
                rewrite_expr(
                    &mut generator.source,
                    variables,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
            }
            for guard in guards {
                rewrite_expr(
                    guard, variables, templates, cache, generated, module, budget,
                )?;
            }
        }
        CoreExpr::SqlQuery { parameters, .. } => {
            for parameter in parameters {
                rewrite_expr(
                    parameter, variables, templates, cache, generated, module, budget,
                )?;
            }
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            for arg in args {
                rewrite_expr(arg, variables, templates, cache, generated, module, budget)?;
            }
            rewrite_expr(
                record, variables, templates, cache, generated, module, budget,
            )?;
        }
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
    Ok(())
}

fn contextual_literal_type(argument: &CoreExpr, expected: &CoreType) -> Option<CoreType> {
    match (argument, expected) {
        (CoreExpr::Binary(_), CoreType::Binary | CoreType::String) => Some(expected.clone()),
        (CoreExpr::Binary(text), _) => {
            let literal = expected.js_string_literal()?;
            serde_json::from_str::<String>(text)
                .is_ok_and(|value| value == literal)
                .then(|| expected.clone())
        }
        _ => None,
    }
}

fn contextual_binding_literal_type(argument: &CoreExpr, expected: &CoreType) -> Option<CoreType> {
    let CoreExpr::Binary(text) = argument else {
        return None;
    };
    let literal = serde_json::from_str::<String>(text).ok()?;
    binding_string_literal_type(expected, &literal)
}

fn binding_string_literal_type(expected: &CoreType, literal: &str) -> Option<CoreType> {
    if expected.js_string_literal() == Some(literal) {
        return Some(expected.clone());
    }
    match expected {
        CoreType::Union(arms) => arms
            .iter()
            .find_map(|arm| binding_string_literal_type(arm, literal)),
        CoreType::Named(name) => {
            let (owner, leaf) = name.rsplit_once('.')?;
            let module = crate::terlan_hir::public_type_path(owner, leaf);
            crate::support::js_binding_registry::contains_string_literal(&module, literal)
                .then(|| expected.clone())
        }
        _ => None,
    }
}

fn apply_contextual_argument_type(argument: &mut CoreExpr, expected: &CoreType) {
    if let CoreExpr::Cast { expr, target_type } = argument {
        contextualize_nested_exact_strings(expr, expected);
        if needs_contextual_type(expr) || contextual_literal_type(expr, expected).is_some() {
            *target_type = expected.clone();
        }
        return;
    }
    if let (
        CoreExpr::Lam {
            params,
            parameter_types,
            body,
        },
        CoreType::Arrow {
            params: expected_params,
            return_type,
        },
    ) = (&mut *argument, expected)
    {
        if params.len() == expected_params.len() {
            *parameter_types = expected_params.iter().cloned().map(Some).collect();
            apply_contextual_argument_type(body, return_type);
        }
        return;
    }
    contextualize_nested_exact_strings(argument, expected);
    if needs_contextual_type(argument)
        || contextual_literal_type(argument, expected).is_some()
        || (matches!(argument, CoreExpr::RecordConstruct { .. })
            && matches!(expected, CoreType::Apply { .. }))
    {
        let expression = std::mem::replace(argument, CoreExpr::Atom("Unit".to_string()));
        *argument = CoreExpr::Cast {
            expr: Box::new(expression),
            target_type: expected.clone(),
        };
    }
}

/// A JavaScript array literal uses the inferred const tuple shape at this call.
fn materialize_const_literal_tuples(argument: &mut CoreExpr, expected: &CoreType) {
    if let CoreExpr::Cast { expr, .. } = argument {
        materialize_const_literal_tuples(expr, expected);
        return;
    }
    if matches!(expected, CoreType::Tuple(_)) {
        if let CoreExpr::List(items) | CoreExpr::Array(items) = argument {
            *argument = CoreExpr::Tuple(std::mem::take(items));
        }
    }
    match (argument, expected) {
        (CoreExpr::Tuple(items), CoreType::Tuple(elements)) => {
            for (item, element) in items.iter_mut().zip(elements) {
                if let CoreTupleTypeElem::Type(expected) = element {
                    materialize_const_literal_tuples(item, expected);
                }
            }
        }
        (CoreExpr::Map(values), CoreType::Map(fields)) => {
            for (value, field) in values.iter_mut().zip(fields) {
                materialize_const_literal_tuples(&mut value.value, &field.value);
            }
        }
        _ => {}
    }
}

fn contextualize_nested_exact_strings(argument: &mut CoreExpr, expected: &CoreType) {
    match (argument, expected) {
        (CoreExpr::Map(values), CoreType::Map(fields)) => {
            for value in values {
                if let Some(field) = fields.iter().find(|field| field.key == value.key) {
                    contextualize_exact_strings(&mut value.value, &field.value);
                }
            }
        }
        (CoreExpr::Tuple(values), CoreType::Tuple(items)) => {
            for (value, item) in values.iter_mut().zip(items) {
                let expected = match item {
                    CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                };
                contextualize_exact_strings(value, expected);
            }
        }
        _ => {}
    }
}

fn contextualize_exact_strings(argument: &mut CoreExpr, expected: &CoreType) {
    if expected.js_string_literal().is_some() {
        apply_contextual_argument_type(argument, expected);
    } else {
        contextualize_nested_exact_strings(argument, expected);
    }
}

fn function_is_generic(function: &CoreFunction) -> bool {
    !function.generic_params.is_empty()
}

fn generic_template<'a>(
    templates: &'a CallableTemplates,
    module: &str,
    function: &str,
    arity: usize,
) -> Option<&'a CoreFunction> {
    callable_templates(templates, module, function, arity)?
        .iter()
        .find(|function| function_is_generic(function))
}

fn callable_templates<'a>(
    templates: &'a CallableTemplates,
    module: &str,
    function: &str,
    arity: usize,
) -> Option<&'a [CoreFunction]> {
    if let Some(candidates) = templates
        .functions
        .get(&(function.to_string(), arity))
        .or_else(|| {
            templates
                .functions
                .get(&(format!("{module}.{function}"), arity))
        })
    {
        return Some(candidates.as_slice());
    }

    // Checked local function references can survive module normalization in
    // their source spelling while the callable inventory is fully qualified.
    // Accept that spelling only when it identifies one callable unambiguously.
    let suffix = format!(".{function}");
    let mut matches = templates
        .functions
        .iter()
        .filter(|((candidate, candidate_arity), _)| {
            *candidate_arity == arity && candidate.ends_with(&suffix)
        })
        .map(|(_, candidates)| candidates.as_slice());
    let candidate = matches.next()?;
    matches.next().is_none().then_some(candidate)
}

mod call_qualification;

use call_qualification::qualify_local_calls;
