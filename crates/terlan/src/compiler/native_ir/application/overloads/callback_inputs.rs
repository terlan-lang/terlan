//! Recover callback inputs from the same concrete arguments as the callee.
use super::callable_lookup::CallableSignature;
use super::*;
use crate::compiler::native_ir::generic_specialization::{contains_generic_parameter, substitute};

type Signature<'a> = (&'a [CoreType], &'a [String]);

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
    single: impl FnOnce() -> Option<&'a CallableSignature>,
) -> Option<Signature<'a>> {
    match candidates {
        Some([candidate]) => Some((&candidate.parameters, &candidate.generic_params)),
        Some(_) => None,
        None => {
            let signature = single()?;
            Some((&signature.parameters, &signature.generic_params))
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
    let Some((params, generics)) =
        signature.filter(|(p, g)| p.len() == args.len() && !g.is_empty())
    else {
        return args.iter_mut().map(rewrite).collect();
    };
    rewrite_arguments(
        args.iter_mut().collect(),
        (params, generics),
        module,
        returns,
        aliases,
        rewrite,
    )
}

/// Physical initializers can spell fields in a different order than their
/// declarations. Match the signature by name and retain expression order.
pub(super) fn rewrite_record(
    fields: &mut [crate::terlan_typeck::CoreRecordExprField],
    decl: &AliasBody,
    module: &str,
    returns: &CallableSignatures,
    aliases: &AliasBodies,
    mut rewrite: impl FnMut(&mut CoreExpr) -> Result<Option<CoreType>, String>,
) -> Result<Vec<Option<CoreType>>, String> {
    let signature = match &decl.body {
        CoreType::Struct {
            fields: declared, ..
        } if fields.iter().any(|f| {
            matches!(
                f.value,
                CoreExpr::Lam { .. } | CoreExpr::RemoteFunRef { .. }
            )
        }) =>
        {
            fields
                .iter()
                .map(|f| {
                    declared
                        .iter()
                        .find(|d| d.name == f.key)
                        .map(|d| d.ty.clone())
                })
                .collect::<Option<Vec<_>>>()
        }
        _ => None,
    };
    let Some(params) = signature else {
        return fields.iter_mut().map(|f| rewrite(&mut f.value)).collect();
    };
    rewrite_arguments(
        fields.iter_mut().map(|f| &mut f.value).collect(),
        (&params, &decl.params),
        module,
        returns,
        aliases,
        rewrite,
    )
}

fn rewrite_arguments(
    mut args: Vec<&mut CoreExpr>,
    (params, generics): Signature<'_>,
    module: &str,
    returns: &CallableSignatures,
    aliases: &AliasBodies,
    mut rewrite: impl FnMut(&mut CoreExpr) -> Result<Option<CoreType>, String>,
) -> Result<Vec<Option<CoreType>>, String> {
    let mut types = vec![None; args.len()];
    let mut callbacks = Vec::new();
    let mut evidence = Some(HashMap::new());
    for (i, (arg, param)) in args.iter_mut().zip(params).enumerate() {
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
            if contains_generic_parameter(param, generics)
                && type_scoring::infer_argument(param, actual, generics, values, aliases).is_err()
            {
                evidence = None;
            }
        }
    }
    for i in callbacks {
        let arg = &mut *args[i];
        let domains = evidence.as_ref().and_then(|values| {
            let arrow = invocation(&params[i]);
            let CoreType::Arrow {
                params,
                return_type,
            } = arrow.as_ref()
            else {
                return None;
            };
            let mut inferred;
            let values = if params
                .iter()
                .any(|p| contains_generic_parameter(&substitute(p, generics, values), generics))
            {
                inferred = values.clone();
                let result = crate::compiler::native_ir::generic_specialization::callback_output(
                    arg,
                    params,
                    return_type,
                    Option::is_none,
                    |probe| rewrite(probe).ok().flatten(),
                )?;
                type_scoring::infer_argument(
                    return_type,
                    &result,
                    generics,
                    &mut inferred,
                    aliases,
                )
                .ok()?;
                &inferred
            } else {
                values
            };
            let domains = params
                .iter()
                .map(|p| substitute(p, generics, values))
                .collect::<Vec<_>>();
            domains
                .iter()
                .all(|domain| {
                    !domain.contains_deferred() && !contains_generic_parameter(domain, generics)
                })
                .then_some(domains)
        });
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
                        current != domain && checked_shape(current) == checked_shape(domain)
                    }) {
                        *ty = Some(domain.clone());
                    }
                }
            }
        }
        types[i] = rewrite(arg)?;
        if types[i].is_some() {
            continue;
        }
        let Some(domains) = domains else { continue };
        let function = match arg {
            CoreExpr::Var(name) => name.clone(),
            CoreExpr::RemoteFunRef {
                module,
                function,
                arity,
            } if *arity == domains.len() => format!("{module}.{function}"),
            _ => continue,
        };
        let Some(sig) = lookup_signature(module, &function, domains.len(), returns) else {
            continue;
        };
        if sig.generic_params.is_empty() || sig.parameters.len() != domains.len() {
            continue;
        }
        let mut bindings = HashMap::new();
        if sig.parameters.iter().zip(&domains).all(|(p, ty)| {
            type_scoring::infer_argument(p, ty, &sig.generic_params, &mut bindings, aliases).is_ok()
        }) {
            let result = substitute(&sig.result, &sig.generic_params, &bindings);
            if !contains_generic_parameter(&result, &sig.generic_params) {
                *arg = crate::compiler::native_ir::generic_specialization::named_callback(
                    function, i, &domains,
                );
                types[i] = rewrite(arg)?;
            }
        }
    }
    Ok(types)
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
