use super::*;

use crate::compiler::native_ir::generic_specialization::{self, CallableTemplates};
use std::rc::Rc;

pub(super) struct BoundSignature {
    templates: Rc<CallableTemplates>,
    name: String,
    bounds: Vec<CoreType>,
}

pub(super) struct CallableSignature {
    pub(super) parameters: Vec<CoreType>,
    pub(super) result: CoreType,
    pub(super) generic_params: Vec<String>,
    pub(super) bound: Option<BoundSignature>,
}

pub(super) type CallableSignatures = HashMap<OverloadKey, CallableSignature>;

/// Collects callable contracts after overload declarations have unique names.
pub(super) fn collect_callable_signatures(cores: &[CoreModule]) -> CallableSignatures {
    let templates = std::cell::OnceCell::new();
    let templates = &templates;
    cores
        .iter()
        .flat_map(|core| {
            core.functions.iter().filter_map(move |function| {
                function.core_return_type.clone().and_then(|result| {
                    let parameters = function
                        .params
                        .iter()
                        .map(|parameter| parameter.core_ty.clone())
                        .collect::<Option<Vec<_>>>()?;
                    Some((
                        (core.module.clone(), function.name.clone(), function.arity),
                        CallableSignature {
                            bound: (!function.generic_bounds.is_empty()).then(|| BoundSignature {
                                templates: Rc::clone(
                                    templates
                                        .get_or_init(|| Rc::new(CallableTemplates::new(cores))),
                                ),
                                name: format!("{}.{}", core.module, function.name),
                                bounds: function.generic_bounds.clone(),
                            }),
                            parameters,
                            result,
                            generic_params:
                                super::super::super::generic_specialization::generic_parameters(
                                    function,
                                ),
                        },
                    ))
                })
            })
        })
        .collect()
}

impl CallableSignature {
    pub(super) fn concrete_arrow(&self) -> Option<CoreType> {
        self.generic_params.is_empty().then(|| CoreType::Arrow {
            params: self.parameters.clone(),
            return_type: Box::new(self.result.clone()),
        })
    }

    /// A callback input can depend on the same trait projection as the
    /// return type. Resolve both with the provider's declaration and bounds.
    pub(super) fn refine_bounds(&self, values: &mut HashMap<String, CoreType>) {
        if let Some(bound) = &self.bound {
            bound.templates.refine_bound_arguments(
                &bound.name,
                &self.generic_params,
                &bound.bounds,
                values,
            );
        }
    }

    /// A bound can link an input to a result even when the two positions
    /// share no declaration binder. A failed or ambiguous projection gives
    /// no evidence to the consuming overload.
    fn bound_result(
        &self,
        arguments: &[Option<CoreType>],
        aliases: &AliasBodies,
    ) -> Option<CoreType> {
        let params = &self.generic_params;
        let mut values = HashMap::new();
        for (parameter, actual) in self.parameters.iter().zip(arguments) {
            if let Some(actual) = actual {
                type_scoring::infer_argument(parameter, actual, params, &mut values, aliases)
                    .ok()?;
            }
        }
        self.refine_bounds(&mut values);
        let result = generic_specialization::substitute(&self.result, params, &values);
        (!generic_specialization::contains_generic_parameter(&result, params)).then_some(result)
    }
}

/// Applies concrete argument evidence to a generic callable's result.
///
/// Overload selection runs before whole-application monomorphization. Its
/// lexical environment must expose the same instantiated result that
/// specialization will emit; otherwise a projected generic payload can
/// revert to its declaration binder before feeding a later overload.
pub(super) fn specialize_callable_result(
    parameters: &[CoreType],
    result: &CoreType,
    generic_params: &[String],
    type_args: &[CoreType],
    arguments: &[Option<CoreType>],
    aliases: &AliasBodies,
) -> CoreType {
    if generic_params.is_empty() {
        return result.clone();
    }
    use super::super::super::generic_specialization::contains_generic_parameter;

    // A checked explicit application can bind parameters that never occur
    // in the value arguments. Preserve them before scoring enclosing calls.
    if type_args.len() == generic_params.len() {
        let bindings = generic_params
            .iter()
            .cloned()
            .zip(type_args.iter().cloned())
            .collect();
        return super::super::super::generic_specialization::substitute(
            result,
            generic_params,
            &bindings,
        );
    }
    let mut substitution = HashMap::new();
    for (parameter, argument) in parameters.iter().zip(arguments) {
        let Some(argument) = argument else {
            continue;
        };
        // This call is already checked. For (Pair[L, R], List[R]) -> L,
        // R may still be a trait projection here. Only parameters that can
        // bind the result should participate in this preliminary inference.
        if !generic_params.iter().any(|name| {
            let binder = std::slice::from_ref(name);
            contains_generic_parameter(parameter, binder)
                && contains_generic_parameter(result, binder)
        }) {
            continue;
        }
        // Infer chained calls with the same alias expansion used for overload selection.
        // A named receiver may itself denote a specialized generic alias.
        let expanded = selection::expose_applied_alias(parameter, argument, aliases, 0);
        let argument = expanded.as_ref().unwrap_or(argument);
        // A receiver can already bind T to a named union. A later argument
        // such as an atom literal checks membership without narrowing T or
        // discarding the other receiver bindings needed by the next call.
        if let CoreType::Named(name) = parameter {
            if let Some(bound @ (CoreType::Named(_) | CoreType::Apply { .. })) =
                substitution.get(name)
            {
                if type_match_score(bound, argument, aliases).is_some() {
                    continue;
                }
            }
        }
        if type_scoring::infer_argument(
            parameter,
            argument,
            generic_params,
            &mut substitution,
            aliases,
        )
        .is_err()
        {
            return result.clone();
        }
    }
    super::super::super::generic_specialization::substitute(result, generic_params, &substitution)
}

/// Bare names cannot match a qualified path. Probe exact owners directly
/// before considering the alternate spelling of a default nominal.
fn lookup<'a, T>(
    current_module: &str,
    function: &str,
    arity: usize,
    table: &'a HashMap<OverloadKey, T>,
) -> Option<&'a T> {
    if let Some(local) = table.get(&(current_module.to_string(), function.to_string(), arity)) {
        return Some(local);
    }
    let (module, method) = function.rsplit_once('.')?;
    if let Some(exact) = table.get(&(module.to_string(), method.to_string(), arity)) {
        return Some(exact);
    }
    let canonical = canonical_callable_path(function);
    table.iter().find_map(|((owner, name, count), value)| {
        (*count == arity
            && (name == method || name.contains('.'))
            && canonical_callable_path(&format!("{owner}.{name}")) == canonical)
            .then_some(value)
    })
}

pub(super) fn local_overload_candidates<'a>(
    current_module: &str,
    function: &str,
    arity: usize,
    groups: &'a HashMap<OverloadKey, Vec<OverloadCandidate>>,
) -> Option<&'a [OverloadCandidate]> {
    lookup(current_module, function, arity, groups).map(Vec::as_slice)
}

pub(super) fn lookup_signature<'a>(
    current_module: &str,
    function: &str,
    arity: usize,
    returns: &'a CallableSignatures,
) -> Option<&'a CallableSignature> {
    lookup(current_module, function, arity, returns)
}

/// A bare reference carries no arity. Index only unique declarations by
/// their complete provider path. Overloads still need contextual evidence.
pub(super) fn function_values(
    returns: &CallableSignatures,
) -> HashMap<String, Option<&CallableSignature>> {
    let mut values = HashMap::new();
    for ((owner, name, _), signature) in returns {
        values
            .entry(format!("{owner}.{name}"))
            .and_modify(|prior| *prior = None)
            .or_insert(Some(signature));
    }
    values
}

/// Seed only unbound reads. Local parameter, pattern and let bindings retain
/// their lexical precedence, including inside the bodies of callbacks.
pub(super) fn bind_function_values(
    module: &str,
    function: &crate::terlan_typeck::CoreFunction,
    clause: &crate::terlan_typeck::CoreFunctionClause,
    values: &HashMap<String, Option<&CallableSignature>>,
    environment: &mut HashMap<String, CoreType>,
) {
    use crate::compiler::native_ir::expression::free_variable_analysis::{
        visit_free_reads, FreeRead,
    };
    let guard = clause
        .guard
        .as_ref()
        .and_then(|guard| guard.core_expr.as_ref());
    for expr in guard.into_iter().chain(clause.body.core_expr.as_ref()) {
        visit_free_reads(function, clause, expr, |read| {
            let FreeRead::Value(name) = read else { return };
            if environment.contains_key(name) || CoreType::implicit_value(name).is_some() {
                return;
            }
            let signature = if name.contains('.') {
                values.get(name)
            } else {
                values.get(&format!("{module}.{name}"))
            };
            if let Some(ty) = signature
                .copied()
                .flatten()
                .and_then(CallableSignature::concrete_arrow)
            {
                environment.insert(name.to_owned(), ty);
            }
        });
    }
}

/// A function passed by name is a value, not a call. Its arity comes from
/// the selected parameter. Keep existing local evidence and leave generic
/// or overloaded callbacks for contextual specialization.
pub(super) fn retain_callback_types(
    parameters: &[CoreType],
    args: &[CoreExpr],
    types: &mut [Option<CoreType>],
    current_module: &str,
    environment: &HashMap<String, CoreType>,
    returns: &CallableSignatures,
) {
    for ((expected, arg), actual) in parameters.iter().zip(args).zip(types) {
        if actual.is_some() {
            continue;
        }
        let arrow = invocation(expected);
        let CoreType::Arrow { params, .. } = arrow.as_ref() else {
            continue;
        };
        let signature = match arg {
            CoreExpr::Var(name) if !environment.contains_key(name) => {
                lookup_signature(current_module, name, params.len(), returns)
            }
            CoreExpr::RemoteFunRef {
                module,
                function,
                arity,
            } if *arity == params.len() => returns.get(&(module.clone(), function.clone(), *arity)),
            _ => None,
        };
        *actual = signature.and_then(CallableSignature::concrete_arrow);
    }
}

/// A qualified function value retains its source name and arity in Core.
/// Resolve it before generic inference looks up the renamed declarations.
/// Sibling arguments can fix the callback inputs even when its output is
/// the only source of a type parameter for the enclosing call.
pub(super) fn resolve_call_result(
    signature: Option<&CallableSignature>,
    type_args: &[CoreType],
    args: &mut [CoreExpr],
    types: &mut [Option<CoreType>],
    current_module: &str,
    groups: &HashMap<OverloadKey, Vec<OverloadCandidate>>,
    aliases: &AliasBodies,
) -> NativeIrResult<Option<CoreType>> {
    let Some(signature) = signature else {
        return Ok(None);
    };
    for (index, (arg, expected)) in args.iter_mut().zip(&signature.parameters).enumerate() {
        let CoreExpr::RemoteFunRef {
            module,
            function,
            arity,
        } = arg
        else {
            continue;
        };
        let Some(candidates) = groups.get(&(module.clone(), function.clone(), *arity)) else {
            continue;
        };
        let specialized = specialize_callable_result(
            &signature.parameters,
            expected,
            &signature.generic_params,
            type_args,
            types,
            aliases,
        );
        let CoreType::Arrow { params, .. } = invocation(&specialized).into_owned() else {
            continue;
        };
        if params.len() != *arity {
            continue;
        }
        let inputs = params
            .into_iter()
            .map(|ty| {
                (!crate::compiler::native_ir::generic_specialization::contains_generic_parameter(
                    &ty,
                    &signature.generic_params,
                ))
                .then_some(ty)
            })
            .collect::<Vec<_>>();
        let selected = select_candidate(
            candidates,
            false,
            &inputs,
            function,
            current_module,
            aliases,
        )?;
        module.clone_from(&selected.module);
        function.clone_from(&selected.internal_name);
        if selected.generic_params.is_empty() {
            types[index] = Some(CoreType::Arrow {
                params: selected.parameters.clone(),
                return_type: Box::new(selected.result.clone()),
            });
        }
    }
    if type_args.is_empty()
        && signature.bound.is_some()
        && generic_specialization::contains_generic_parameter(
            &signature.result,
            &signature.generic_params,
        )
    {
        return Ok(signature.bound_result(types, aliases));
    }
    let result = specialize_callable_result(
        &signature.parameters,
        &signature.result,
        &signature.generic_params,
        type_args,
        types,
        aliases,
    );
    // A missing receiver (for example a trait-provided calculation in a
    // let binding) can leave a bare return parameter unresolved. It belongs
    // to the callee, not to the caller's nominal types. Let the other
    // arguments select a unique overload, or report ambiguity as usual.
    if matches!(&result, CoreType::Named(name) if signature.generic_params.contains(name)) {
        return Ok(None);
    }
    Ok(Some(result))
}

/// Collapses only a repeated default nominal segment in a qualified callable
/// owner (`pkg.Handler.Handler.handle` -> `pkg.Handler.handle`).
fn canonical_callable_path(path: &str) -> String {
    let Some((owner, method)) = path.rsplit_once('.') else {
        return path.to_string();
    };
    let Some((parent, leaf)) = owner.rsplit_once('.') else {
        return path.to_string();
    };
    if parent.rsplit('.').next() == Some(leaf) {
        format!("{parent}.{method}")
    } else {
        path.to_string()
    }
}
