use super::*;

#[derive(Clone, Debug)]
pub(super) struct CallableSignature {
    pub(super) parameters: Vec<CoreType>,
    pub(super) result: CoreType,
    pub(super) generic_params: Vec<String>,
}

pub(super) type CallableSignatures = HashMap<OverloadKey, CallableSignature>;

/// Collects callable contracts after overload declarations have unique names.
pub(super) fn collect_callable_signatures(cores: &[CoreModule]) -> CallableSignatures {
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
    arguments: &[Option<CoreType>],
) -> CoreType {
    if generic_params.is_empty() {
        return result.clone();
    }
    let mut substitution = HashMap::new();
    for (parameter, argument) in parameters.iter().zip(arguments) {
        let Some(argument) = argument else {
            continue;
        };
        if super::super::super::generic_specialization::unify(
            parameter,
            argument,
            generic_params,
            &mut substitution,
        )
        .is_err()
        {
            return result.clone();
        }
    }
    super::super::super::generic_specialization::substitute(result, generic_params, &substitution)
}

/// Finds a local or already-qualified overload group.
pub(super) fn local_overload_candidates<'a>(
    current_module: &str,
    function: &str,
    arity: usize,
    groups: &'a HashMap<OverloadKey, Vec<OverloadCandidate>>,
) -> Option<&'a [OverloadCandidate]> {
    if let Some(candidates) = groups.get(&(current_module.to_string(), function.to_string(), arity))
    {
        return Some(candidates);
    }
    groups
        .iter()
        .find_map(|((module, name, candidate_arity), candidates)| {
            (*candidate_arity == arity
                && canonical_callable_path(&format!("{module}.{name}"))
                    == canonical_callable_path(function))
            .then_some(candidates.as_slice())
        })
}

/// Looks up a non-overloaded local or qualified call result.
pub(super) fn lookup_call_return(
    current_module: &str,
    function: &str,
    arity: usize,
    arguments: &[Option<CoreType>],
    returns: &CallableSignatures,
) -> Option<CoreType> {
    returns
        .get(&(current_module.to_string(), function.to_string(), arity))
        .map(|signature| {
            specialize_callable_result(
                &signature.parameters,
                &signature.result,
                &signature.generic_params,
                arguments,
            )
        })
        .or_else(|| {
            returns
                .iter()
                .find_map(|((module, name, candidate_arity), signature)| {
                    (*candidate_arity == arity
                        && canonical_callable_path(&format!("{module}.{name}"))
                            == canonical_callable_path(function))
                    .then(|| {
                        specialize_callable_result(
                            &signature.parameters,
                            &signature.result,
                            &signature.generic_params,
                            arguments,
                        )
                    })
                })
        })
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
