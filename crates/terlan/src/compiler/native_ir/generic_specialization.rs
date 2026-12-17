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
#[path = "generic_specialization/contextual_arguments.rs"]
mod contextual_arguments;
mod contextual_result;
mod control_flow;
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
mod propagation;
mod stored_record;
mod templates;
mod type_relation;
#[path = "generic_specialization/type_substitution.rs"]
mod type_substitution;
use contextual_arguments::{
    apply_call_argument_type, apply_contextual_argument_type, contextual_binding_literal_type,
    contextual_literal_type, materialize_const_literal_tuples,
};
pub(super) use generic_unification::substitute;
pub(super) use generic_unification::unify;
pub(super) use inference::contains_implicit_generic_type;
pub(super) use inference::infer_type;
use inference::{
    common_concrete_parameter_types, const_method_widened_fields, infer_generic_argument_types,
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
mod reuse;
pub(super) use reuse::RewriteCache;

pub(super) fn specialize_application_generics_with_budget(
    cores: &mut [CoreModule],
    budget: &mut super::specialization_budget::SpecializationBudget,
) -> Result<(), String> {
    specialize_application_generics(cores, budget, false, None)
}

pub(super) fn specialize_application_generics(
    cores: &mut [CoreModule],
    budget: &mut super::specialization_budget::SpecializationBudget,
    retain_generic_templates: bool,
    reuse: Option<&super::FunctionReuse>,
) -> Result<(), String> {
    materialize_nominal_parameters(cores);
    let templates = application_callable_templates(cores);
    if templates.functions.is_empty() {
        return Ok(());
    }
    let mut cache = reuse.and_then(|reuse| reuse.generic.lock().ok());
    let mut pass = cache
        .as_deref_mut()
        .and_then(|cache| cache.pass(cores, retain_generic_templates));
    let initial_charges = budget.consumed();
    for core in cores.iter_mut() {
        specialize_core(
            core,
            &templates,
            budget,
            retain_generic_templates,
            pass.as_mut(),
        )?;
    }
    if let Some(pass) = pass {
        pass.report(
            retain_generic_templates,
            budget.consumed() - initial_charges,
        );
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
        let constructors = core
            .constructors
            .iter()
            .map(|value| value.name.clone())
            .chain(
                core.types
                    .iter()
                    .filter(|value| matches!(value.core_body, Some(CoreType::Struct { .. })))
                    .map(|value| value.name.clone()),
            )
            .collect::<HashSet<_>>();
        for function in &core.functions {
            let mut template = function.clone();
            qualify_local_calls(&mut template, &core.module, &local, &constructors);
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
        let mut scoped_parameters = std::borrow::Cow::Borrowed(&nominal_parameters);
        for declaration in &core.types {
            if !declaration.params.is_empty() {
                scoped_parameters
                    .to_mut()
                    .insert(declaration.name.clone(), declaration.parameter_names());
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
    cache: &mut module::Specializations,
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
            *expr = CoreExpr::FunctionCall {
                callee: Box::new(CoreExpr::Var(function.clone())),
                args: std::mem::take(args),
            };
        }
    }
    match expr {
        CoreExpr::Call {
            type_args,
            function,
            args,
        } => {
            // Generic receiver bodies bypass early overload rewriting until
            // their type parameters are instantiated. Preserve the checked
            // receiver type for argument inference, but never interpret its
            // private evidence marker as an explicit function type argument.
            let receiver_type_evidence = super::application::take_receiver_type_evidence(type_args);
            if let Some(resolved) = inference::qualified_trait_callable(
                function, args, type_args, variables, templates, module,
            ) {
                // A checked trait witness can belong to the caller of an
                // imported generic, not to the module holding its clone.
                // Specialize that exact private body locally. Ordinary calls
                // must still pass the normal module visibility checks.
                if let Some(witness) =
                    private_trait_witness(templates, module, function, &resolved, args.len())
                {
                    let key = (resolved.clone(), vec![format!("arity:{}", args.len())]);
                    let local = if let Some(local) = cache.lookup(&key) {
                        local.clone()
                    } else {
                        let local = cache.admit(module, key, budget)?;
                        let mut body = witness.clone();
                        body.name = local.clone();
                        // The clone is executable code, not another impl.
                        body.trait_method = None;
                        generated.push(body);
                        local
                    };
                    *function = local;
                } else {
                    *function = resolved;
                }
            } else if let Some(method) = function.rsplit_once('.').and_then(|(owner, method)| {
                crate::terlan_typeck::bound_trait_dispatch_name(owner).map(|_| method.to_string())
            }) {
                for argument in args.iter_mut() {
                    rewrite_expr(
                        argument, variables, templates, cache, generated, module, budget,
                    )?;
                }
                *expr = CoreExpr::RemoteCall {
                    type_args: std::mem::take(type_args),
                    module: "__receiver__".to_string(),
                    function: method,
                    args: std::mem::take(args),
                };
                return Ok(());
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
                    apply_call_argument_type(argument, &expected, |arg| {
                        infer_type(arg, variables, templates, module)
                    });
                }
            }
            let selected = generic_template(templates, module, function, args.len())
                .map(|template| templates.instantiate_constructors(template, type_args, module));
            let template = selected.as_deref();
            let mut argument_types = template
                .map(|template| {
                    infer_generic_argument_types(
                        template, args, type_args, variables, templates, module,
                    )
                })
                .transpose()?;
            if let (Some(receiver), Some(argument_types)) =
                (receiver_type_evidence, argument_types.as_mut())
            {
                if let Some(receiver_type) = argument_types.first_mut() {
                    // Dispatch can identify the owner without carrying its type
                    // arguments. Keep the concrete application inferred from
                    // the payload when both identify the same declaration.
                    let erases_arguments = matches!(
                        (&receiver, &*receiver_type),
                        (CoreType::Named(owner), CoreType::Apply { constructor, .. })
                            if owner == constructor
                    );
                    if !erases_arguments {
                        *receiver_type = receiver;
                    }
                }
            }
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
                    apply_call_argument_type(argument, expected, |arg| {
                        infer_type(arg, variables, templates, module)
                    });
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
            // An empty list supplies no value for a nested parameter. Resolve
            // explicit arguments, other inputs and trait evidence first.
            for (parameter, actual) in template.params.iter().zip(&argument_types) {
                if super::empty_list_values::is_bottom_list(actual) {
                    super::empty_list_values::bind_missing_element_parameters(
                        parameter
                            .core_ty
                            .as_ref()
                            .expect("validated generic signature"),
                        &template.generic_params,
                        &mut substitution,
                    );
                }
            }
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
            let mut parameters = Vec::with_capacity(template.params.len());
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
                apply_call_argument_type(argument, &expected, |arg| {
                    infer_type(arg, variables, templates, module)
                });
                parameters.push(expected);
            }
            if let Some(intrinsic) = specialized_vm_process_intrinsic(template, args, &substitution)
            {
                *expr = intrinsic;
                return Ok(());
            }
            // The body depends on the instantiated signature and all type witnesses.
            // Different literals accepted by the same parameter share its body.
            let key = (
                template.name.clone(),
                parameters
                    .iter()
                    .map(|ty| specialization_contract(ty.clone(), templates))
                    .chain(template.generic_params.iter().map(|name| {
                        let ty = substitute(
                            &CoreType::Named(name.clone()),
                            &template.generic_params,
                            &substitution,
                        );
                        format!("type:{}", specialization_contract(ty, templates))
                    }))
                    .collect(),
            );
            if let Some(inlined) = inline_record_forwarder(template, args) {
                // Keep the instantiated layout when the constructor call
                // disappears. Field names alone cannot distinguish owners.
                *expr = match &template.core_return_type {
                    Some(result @ CoreType::Apply { .. }) => CoreExpr::Cast {
                        expr: Box::new(inlined),
                        target_type: substitute(result, &template.generic_params, &substitution),
                    },
                    _ => inlined,
                };
                return Ok(());
            }
            if let Some(name) = cache.lookup(&key) {
                *function = name.clone();
                type_args.clear();
                return Ok(());
            }
            let name = cache.admit(module, key, budget)?;
            let mut specialized = template.clone();
            specialized.name = name.clone();
            specialized.public = false;
            specialized.generic_params.clear();
            specialized.generic_bounds.clear();
            for (parameter, ty) in specialized.params.iter_mut().zip(parameters) {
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
            templates.bind_trait_instances(&mut specialized, template, &substitution);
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
        CoreExpr::FunctionCall { callee, args } => {
            // Static normalization may turn an alias into a direct call.
            // Preserve the checked argument layout before that loses the
            // arrow type, including calls followed by a continuation.
            if let Some(CoreType::Arrow { params, .. }) =
                infer_type(callee, variables, templates, module)
            {
                if params.len() == args.len() {
                    for (argument, expected) in args.iter_mut().zip(&params) {
                        apply_call_argument_type(argument, expected, |arg| {
                            infer_type(arg, variables, templates, module)
                        });
                    }
                }
            }
            rewrite_expr(
                callee, variables, templates, cache, generated, module, budget,
            )?;
            for arg in args {
                rewrite_expr(arg, variables, templates, cache, generated, module, budget)?;
            }
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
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
            for (operand, ty, other) in [
                (left, left_type.as_ref(), right_type.as_ref()),
                (right, right_type.as_ref(), left_type.as_ref()),
            ] {
                let refined = ty.zip(other).and_then(|(own, peer)| {
                    contextual_result::comparison_type(
                        operand, own, peer, variables, templates, module,
                    )
                });
                let ty = refined.as_ref().or(ty);
                // Preserve aggregate operand schemas before calls receive
                // specialized names. Equality returns Bool, so its enclosing
                // result cannot supply the literals' managed layouts later.
                rewrite_expr(
                    operand, variables, templates, cache, generated, module, budget,
                )?;
                if let Some(ty) = ty.filter(|ty| !contains_implicit_generic_type(ty)) {
                    // Widen at this use only. A local product may also be read
                    // as its exact tuple or compared with a different union.
                    if let (CoreType::Tuple(_), Some(union @ CoreType::Union(_))) = (ty, other) {
                        if !contains_implicit_generic_type(union)
                            && matches!(operand.as_ref(), CoreExpr::Var(_) | CoreExpr::Call { .. })
                        {
                            apply_call_argument_type(operand, union, |_| Some(ty.clone()));
                            continue;
                        }
                    }
                    apply_contextual_argument_type(operand, ty);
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
        CoreExpr::Lam { .. }
        | CoreExpr::Let { .. }
        | CoreExpr::If { .. }
        | CoreExpr::Case { .. }
        | CoreExpr::Try { .. } => {
            control_flow::rewrite(expr, variables, templates, cache, generated, module, budget)?;
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            let mut locals = variables.clone();
            for generator in generators {
                let source = infer_type(&generator.source, &locals, templates, module);
                rewrite_expr(
                    &mut generator.source,
                    &locals,
                    templates,
                    cache,
                    generated,
                    module,
                    budget,
                )?;
                super::collection_intrinsic_specialization::bind_generator(
                    &generator.pattern,
                    source.as_ref(),
                    &mut locals,
                );
            }
            for guard in guards {
                rewrite_expr(guard, &locals, templates, cache, generated, module, budget)?;
            }
            rewrite_expr(expr, &locals, templates, cache, generated, module, budget)?;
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

/// Converts a receiver-resolved generic VM operation into its typed
/// intrinsic before the source `native` placeholder can be specialized.
fn specialized_vm_process_intrinsic(
    template: &CoreFunction,
    args: &[CoreExpr],
    substitution: &HashMap<String, CoreType>,
) -> Option<CoreExpr> {
    let (module, function) = template.name.rsplit_once('.')?;
    if !matches!(module, "std.vm.Process" | "std.vm.Message") {
        return None;
    }
    let parameter = template.generic_params.first()?;
    let value_type = substitute(
        &CoreType::Named(parameter.clone()),
        &template.generic_params,
        substitution,
    );
    if contains_generic_parameter(&value_type, &template.generic_params) {
        return None;
    }
    // Message wrappers erase after type checking, including when receiver
    // resolution supplies the payload type instead of explicit syntax.
    if module == "std.vm.Message" {
        return (matches!(function, "wrap" | "unwrap") && args.len() == 1).then(|| args[0].clone());
    }
    crate::terlan_typeck::core_intrinsic_lowering::core_typed_process_intrinsic_expr_from_core_parts(
        "std.vm.Process",
        function,
        value_type,
        args.to_vec(),
        crate::terlan_syntax::span::Span::new(0, 0),
    )
}

fn function_is_generic(function: &CoreFunction) -> bool {
    !function.generic_params.is_empty()
}

/// Only a resolved, compiler-checked trait operation carries this evidence.
/// A qualified free function with the same spelling grants no access.
fn private_trait_witness<'a>(
    templates: &'a CallableTemplates,
    module: &str,
    operation: &str,
    resolved: &str,
    arity: usize,
) -> Option<&'a CoreFunction> {
    let (owner, method) = operation.rsplit_once('.')?;
    let bound = crate::terlan_typeck::bound_trait_dispatch_name(owner);
    let [candidate] = callable_templates(templates, module, resolved, arity)? else {
        return None;
    };
    let identity = candidate.trait_method.as_ref()?;
    (!candidate.public
        && !function_is_generic(candidate)
        && candidate
            .source
            .as_ref()
            .is_some_and(|source| source.module != module)
        && identity.method == method
        && (bound == Some(identity.trait_name.as_str())
            || bound.unwrap_or(owner) == identity.dispatch_owner()))
    .then_some(candidate)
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

/// Use a nominal anchor for an exact non-generic declaration in the cache
/// key. Keep the original checked types in the body and at the call site.
fn specialization_contract(mut ty: CoreType, templates: &CallableTemplates) -> String {
    fn normalize(ty: &mut CoreType, templates: &CallableTemplates) {
        match ty {
            CoreType::Struct { name, fields } if templates.is_declared_struct(name, fields) => {
                *ty = CoreType::Named(std::mem::take(name));
            }
            CoreType::Apply { args, .. } | CoreType::Union(args) => {
                for arg in args {
                    normalize(arg, templates);
                }
            }
            CoreType::List(item) => normalize(item, templates),
            CoreType::Tuple(items) => {
                for item in items {
                    let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) = item;
                    normalize(ty, templates);
                }
            }
            CoreType::Map(fields) => {
                for field in fields {
                    normalize(&mut field.value, templates);
                }
            }
            CoreType::Arrow {
                params,
                return_type,
            } => {
                for param in params {
                    normalize(param, templates);
                }
                normalize(return_type, templates);
            }
            _ => {}
        }
    }
    normalize(&mut ty, templates);
    ty.contract_text()
}

#[test]
fn private_trait_witness_requires_exact_checked_dispatch() {
    use crate::terlan_typeck::{bound_trait_dispatch_owner, lower_syntax_module_output_to_core};
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(
        "module app.Owner. pub trait Label[T] { (value: T) label(): Int. }. impl Label for Int { (value: Int) label(): Int -> value. }.",
    ).unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    let owner = lower_syntax_module_output_to_core(&syntax, &resolved);
    let method = owner
        .functions
        .iter()
        .find(|f| f.trait_method.is_some())
        .unwrap();
    let target = format!("{}.{}", owner.module, method.name);
    let identity = method.trait_method.as_ref().unwrap();
    let checked = format!("{}.label", bound_trait_dispatch_owner(&identity.trait_name));
    let specific = format!("{}.label", identity.dispatch_owner());
    let templates = application_callable_templates(&[owner]);
    for (operation, visible) in [
        (checked.as_str(), true),
        (specific.as_str(), true),
        ("other.Label.label", false),
        ("app.Owner.label", false),
        (&target, false),
    ] {
        let witness = private_trait_witness(&templates, "app.Consumer", operation, &target, 1);
        assert_eq!(witness.is_some(), visible, "{operation}");
    }
}
