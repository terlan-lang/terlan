//! Recover callback inputs from the same concrete arguments as the callee.
use super::callable_lookup::CallableSignature;
use super::*;
use crate::compiler::native_ir::generic_specialization::{contains_generic_parameter, substitute};

pub(super) struct Signature<'a> {
    params: &'a [CoreType],
    generics: &'a [String],
    declaration: Option<&'a CallableSignature>,
}

pub(super) fn has_callback(args: &[CoreExpr], environment: &HashMap<String, CoreType>) -> bool {
    args.iter().any(|arg| match arg {
        CoreExpr::Lam { .. } | CoreExpr::RemoteFunRef { .. } => true,
        CoreExpr::Var(name) => !environment.contains_key(name),
        _ => false,
    })
}

/// An ambiguous group must not supply a contextual parameter type.
pub(super) fn unique_signature<'a>(
    candidates: Option<&'a [OverloadCandidate]>,
    returns: &'a CallableSignatures,
    single: impl FnOnce() -> Option<&'a CallableSignature>,
) -> Option<Signature<'a>> {
    match candidates {
        Some([candidate]) => Some(Signature {
            params: &candidate.parameters,
            generics: &candidate.generic_params,
            declaration: returns.get(&(
                candidate.module.clone(),
                candidate.internal_name.clone(),
                candidate.arity,
            )),
        }),
        Some(_) => None,
        None => {
            let signature = single()?;
            Some(Signature {
                params: &signature.parameters,
                generics: &signature.generic_params,
                declaration: Some(signature),
            })
        }
    }
}

/// Check non-callback evidence first while retaining the source argument
/// positions. No expression is duplicated or reordered in emitted code.
pub(super) fn rewrite(
    args: &mut [CoreExpr],
    signature: Option<Signature<'_>>,
    module: &str,
    returns: &CallableSignatures,
    aliases: &AliasBodies,
    rewrite: impl FnMut(&mut CoreExpr) -> Result<Option<CoreType>, String>,
) -> Result<Vec<Option<CoreType>>, String> {
    let Some(signature) =
        signature.filter(|s| s.params.len() == args.len() && !s.generics.is_empty())
    else {
        return args.iter_mut().map(rewrite).collect();
    };
    rewrite_arguments(
        args.iter_mut().collect(),
        Contracts::Call(signature),
        module,
        returns,
        aliases,
        rewrite,
    )
    .map(|(types, _)| types)
}

/// Named constructor arguments have already been put in declaration order.
/// Raw fields still have their keys. Reuse the substitutions that supplied
/// callback inputs for the result instead of unifying every field twice.
pub(super) fn rewrite_record<'a>(
    name: &str,
    fields: impl ExactSizeIterator<Item = (Option<&'a str>, &'a mut CoreExpr)>,
    decl: &AliasBody,
    module: &str,
    returns: &CallableSignatures,
    aliases: &AliasBodies,
    mut rewrite: impl FnMut(&mut CoreExpr) -> Result<Option<CoreType>, String>,
) -> Result<Option<CoreType>, String> {
    let mut params = Vec::with_capacity(fields.len());
    let mut args = Vec::with_capacity(fields.len());
    for (index, (key, value)) in fields.enumerate() {
        if let CoreType::Struct {
            fields: declared, ..
        } = &decl.body
        {
            let field = match key {
                Some(key) => declared.iter().find(|f| f.name == key),
                None => declared.get(index),
            };
            if let Some(field) = field {
                params.push(&field.ty);
            }
        }
        args.push(value);
    }
    let fallback = || CoreType::Named(name.to_owned());
    if params.len() != args.len() {
        for arg in args {
            rewrite(arg)?;
        }
        return Ok(Some(fallback()));
    }
    let (_, bindings) = rewrite_arguments(
        args,
        Contracts::Record { params, decl },
        module,
        returns,
        aliases,
        rewrite,
    )?;
    let inferred = bindings.and_then(|mut values| {
        decl.params
            .iter()
            .map(|p| values.remove(p))
            .collect::<Option<Vec<_>>>()
    });
    Ok(Some(inferred.map_or_else(fallback, |args| {
        CoreType::Apply {
            constructor: name.to_owned(),
            args,
        }
    })))
}

type CheckedArguments = (Vec<Option<CoreType>>, Option<HashMap<String, CoreType>>);

/// Borrow declaration types throughout the pass, even when source fields
/// appear in a different order. A record also needs the final substitution.
enum Contracts<'a> {
    Call(Signature<'a>),
    Record {
        params: Vec<&'a CoreType>,
        decl: &'a AliasBody,
    },
}

fn rewrite_arguments(
    mut args: Vec<&mut CoreExpr>,
    contracts: Contracts<'_>,
    module: &str,
    returns: &CallableSignatures,
    aliases: &AliasBodies,
    mut rewrite: impl FnMut(&mut CoreExpr) -> Result<Option<CoreType>, String>,
) -> Result<CheckedArguments, String> {
    let parameter = |index: usize| match &contracts {
        Contracts::Call(signature) => &signature.params[index],
        Contracts::Record { params, .. } => params[index],
    };
    let (generics, declaration) = match &contracts {
        Contracts::Call(signature) => (signature.generics, signature.declaration),
        Contracts::Record { decl, .. } => (decl.params.as_slice(), None),
    };
    let record = matches!(&contracts, Contracts::Record { .. });
    let mut types = vec![None; args.len()];
    let mut callbacks = Vec::new();
    let mut evidence = Some(HashMap::new());
    for (i, arg) in args.iter_mut().enumerate() {
        let param = parameter(i);
        if matches!(
            arg,
            CoreExpr::Lam { .. } | CoreExpr::RemoteFunRef { .. } | CoreExpr::Var(_)
        ) && matches!(invocation(param).as_ref(), CoreType::Arrow { .. })
        {
            callbacks.push(i);
            continue;
        }
        types[i] = rewrite(arg)?;
        if let (Some(values), Some(actual)) = (&mut evidence, &types[i]) {
            if (record || contains_generic_parameter(param, generics))
                && type_scoring::infer_argument(param, actual, generics, values, aliases).is_err()
            {
                evidence = None;
            }
        }
    }
    // A callback can supply another callback's input through its result.
    // Prefer proven inputs over speculative output probes. Consume each
    // slot once and leave the emitted operands in source order.
    while !callbacks.is_empty() {
        if let (Some(declaration), Some(values)) = (declaration, &mut evidence) {
            declaration.refine_bounds(values);
        }
        let ready = evidence.as_ref().and_then(|values| {
            use crate::compiler::native_ir::generic_specialization::ready_callback;
            let resolved = |slots: &[usize], bindings: &HashMap<String, CoreType>| {
                let (slot, CoreType::Arrow { params, .. }) = ready_callback(
                    slots.iter().copied(),
                    |i| Some(parameter(i)),
                    generics,
                    bindings,
                )?
                else {
                    return None;
                };
                Some((slot, params))
            };
            resolved(&callbacks, values).or_else(|| {
                callbacks.iter().copied().enumerate().find_map(|(slot, i)| {
                    let arrow = invocation(parameter(i));
                    let CoreType::Arrow {
                        params,
                        return_type,
                    } = arrow.as_ref()
                    else {
                        return None;
                    };
                    if !contains_generic_parameter(return_type, generics) {
                        return None;
                    }
                    let result =
                        crate::compiler::native_ir::generic_specialization::callback_output(
                            args[i],
                            params,
                            return_type,
                            // The checker can already have solved a shared input
                            // from this very result, erasing a transparent alias
                            // or a String inside a tuple. Probe independently,
                            // then require agreement before restoring its spelling.
                            |_| true,
                            |probe| rewrite(probe).ok().flatten(),
                        )?;
                    if let CoreExpr::Lam {
                        parameter_types, ..
                    } = &*args[i]
                    {
                        for (domain, input) in params.iter().zip(parameter_types) {
                            if domain == return_type.as_ref()
                                && input.as_ref().is_some_and(|ty| {
                                    !type_scoring::same_checked_input(ty, &result, aliases)
                                })
                            {
                                return None;
                            }
                        }
                    }
                    let mut inferred = values.clone();
                    type_scoring::infer_argument(
                        return_type,
                        &result,
                        generics,
                        &mut inferred,
                        aliases,
                    )
                    .ok()?;
                    resolved(&[i], &inferred).map(|(_, inputs)| (slot, inputs))
                })
            })
        });
        let (slot, domains) = ready.map_or((0, None), |(i, inputs)| (i, Some(inputs)));
        let i = callbacks.remove(slot);
        let arg = &mut *args[i];
        if let (
            Some(domains),
            CoreExpr::Lam {
                parameter_types,
                params,
                ..
            },
        ) = (&domains, &mut *arg)
        {
            if domains.len() == params.len() {
                parameter_types.resize_with(domains.len(), || None);
                for (ty, domain) in parameter_types.iter_mut().zip(domains) {
                    if ty.as_ref().is_none_or(|current| {
                        current != domain
                            && type_scoring::same_checked_input(current, domain, aliases)
                    }) {
                        *ty = Some(domain.clone());
                    }
                }
            }
        }
        types[i] = rewrite(arg)?;
        if types[i].is_none() {
            if let Some(domains) = domains {
                if resolve_named(arg, i, &domains, module, returns, aliases) {
                    types[i] = rewrite(arg)?;
                }
            }
        }
        if record || !callbacks.is_empty() {
            if let (Some(values), Some(actual)) = (&mut evidence, &types[i]) {
                let expected = invocation(parameter(i));
                if type_scoring::infer_argument(&expected, actual, generics, values, aliases)
                    .is_err()
                {
                    evidence = None;
                }
            }
        }
    }
    Ok((types, evidence))
}

fn resolve_named(
    arg: &mut CoreExpr,
    i: usize,
    domains: &[CoreType],
    module: &str,
    returns: &CallableSignatures,
    aliases: &AliasBodies,
) -> bool {
    let function = match arg {
        CoreExpr::Var(name) => name.clone(),
        CoreExpr::RemoteFunRef {
            module,
            function,
            arity,
        } if *arity == domains.len() => format!("{module}.{function}"),
        _ => return false,
    };
    let Some(sig) = lookup_signature(module, &function, domains.len(), returns) else {
        return false;
    };
    if sig.generic_params.is_empty() || sig.parameters.len() != domains.len() {
        return false;
    }
    let mut bindings = HashMap::new();
    if sig.parameters.iter().zip(domains).all(|(p, ty)| {
        type_scoring::infer_argument(p, ty, &sig.generic_params, &mut bindings, aliases).is_ok()
    }) {
        let result = substitute(&sig.result, &sig.generic_params, &bindings);
        if !contains_generic_parameter(&result, &sig.generic_params) {
            *arg = crate::compiler::native_ir::generic_specialization::named_callback(
                function, i, domains,
            );
            return true;
        }
    }
    false
}

/// Compare the checked callback against a concrete input without rewriting
/// the declaration or its dispatch identity. The checker erases text to
/// Binary and can expand standard aliases in callback parameters.
pub(super) fn checked_shape(ty: &CoreType) -> CoreType {
    use crate::compiler::native_ir::{
        expression::structural_option_payload, generic_specialization::constructor_payload_type,
        standard_abi,
    };
    if let Some(payload) = structural_option_payload(ty) {
        return CoreType::Apply {
            constructor: "Option".into(),
            args: vec![checked_shape(payload)],
        };
    }
    if matches!(ty, CoreType::Union(arms) if arms.len()==2 && arms.iter().all(|arm| matches!(arm, CoreType::Tuple(fields) if fields.len()==2)))
    {
        if let (Some(ok), Some(err)) = (
            constructor_payload_type(ty, "Ok"),
            constructor_payload_type(ty, "Err"),
        ) {
            return CoreType::Apply {
                constructor: "Result".into(),
                args: vec![checked_shape(ok), checked_shape(err)],
            };
        }
    }
    match ty {
        CoreType::String => CoreType::Binary,
        CoreType::Apply { constructor, args }
            if standard_abi::list(constructor) && args.len() == 1 =>
        {
            CoreType::List(Box::new(checked_shape(&args[0])))
        }
        _ => ty.map_children(checked_shape),
    }
}
