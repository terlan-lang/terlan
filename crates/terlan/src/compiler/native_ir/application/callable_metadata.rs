use super::*;

pub(super) fn candidate_core_types(candidates: &[Candidate<'_>]) -> HashMap<usize, Arc<CoreType>> {
    candidates
        .iter()
        .enumerate()
        .filter_map(|(index, candidate)| {
            super::super::dynamic_return::inferred_dynamic_return_type(candidate.function)
                .or_else(|| candidate.function.core_return_type.clone())
                .map(|core_type| (index, Arc::new(core_type)))
        })
        .collect()
}

pub(super) type ModuleLoweringEnvironment = (
    HashMap<CallIdentity, usize>,
    HashMap<CallIdentity, NativeType>,
    super::super::NativeFunctionCoreTypes,
    HashMap<CallIdentity, NativeCallableShape>,
    HashSet<(String, usize)>,
);

pub(super) fn module_lowering_environments<'a>(
    cores: &[&'a CoreModule],
    candidate_resolvers: &HashMap<String, HashMap<CallIdentity, usize>>,
    candidate_to_native: &HashMap<usize, usize>,
    candidates: &[Candidate<'_>],
    constructor_layouts: &HashMap<String, super::super::constructors::NativeConstructorLayouts>,
    core_types: &HashMap<usize, Arc<CoreType>>,
    suspending: &HashSet<usize>,
) -> HashMap<&'a str, ModuleLoweringEnvironment> {
    cores
        .iter()
        .map(|core| {
            let resolver = &candidate_resolvers[&core.module];
            let constructors = &constructor_layouts[&core.module];
            (
                core.module.as_str(),
                (
                    native_resolver(resolver, candidate_to_native),
                    native_function_types(resolver, candidate_to_native, candidates, constructors),
                    native_function_core_types(resolver, candidate_to_native, core_types),
                    native_callable_shapes(resolver, candidate_to_native, candidates, constructors),
                    resolved_names(resolver, suspending),
                ),
            )
        })
        .collect()
}

pub(super) fn selected_module_candidate_indices(
    cores: &[&CoreModule],
    candidates: &[Candidate<'_>],
    selected: &[bool],
) -> Vec<Vec<usize>> {
    cores
        .iter()
        .map(|core| {
            candidates
                .iter()
                .enumerate()
                .filter_map(|(index, candidate)| {
                    (selected[index] && candidate.core.module == core.module).then_some(index)
                })
                .collect()
        })
        .collect()
}

pub(super) fn native_resolver(
    resolver: &HashMap<CallIdentity, usize>,
    candidate_to_native: &HashMap<usize, usize>,
) -> HashMap<CallIdentity, usize> {
    resolver
        .iter()
        .filter_map(|(identity, candidate)| {
            candidate_to_native
                .get(candidate)
                .map(|native| (identity.clone(), *native))
        })
        .collect()
}

pub(super) fn native_function_types(
    resolver: &HashMap<CallIdentity, usize>,
    candidate_to_native: &HashMap<usize, usize>,
    candidates: &[Candidate<'_>],
    constructors: &super::super::constructors::NativeConstructorLayouts,
) -> HashMap<CallIdentity, NativeType> {
    resolver
        .iter()
        .filter(|(_, candidate)| candidate_to_native.contains_key(candidate))
        .filter_map(|(identity, candidate)| {
            native_return_type_with_constructors(candidates[*candidate].function, constructors)
                .map(|native_type| (identity.clone(), native_type))
        })
        .collect()
}

pub(super) fn native_function_core_types(
    resolver: &HashMap<CallIdentity, usize>,
    candidate_to_native: &HashMap<usize, usize>,
    candidate_core_types: &HashMap<usize, Arc<CoreType>>,
) -> super::super::NativeFunctionCoreTypes {
    resolver
        .iter()
        .filter(|(_, candidate)| candidate_to_native.contains_key(candidate))
        .filter_map(|(identity, candidate)| {
            candidate_core_types
                .get(candidate)
                .map(|core_type| (identity.clone(), Arc::clone(core_type)))
        })
        .collect()
}

pub(super) fn native_callable_shapes(
    resolver: &HashMap<CallIdentity, usize>,
    candidate_to_native: &HashMap<usize, usize>,
    candidates: &[Candidate<'_>],
    constructors: &super::super::constructors::NativeConstructorLayouts,
) -> HashMap<CallIdentity, NativeCallableShape> {
    resolver
        .iter()
        .filter(|(_, candidate)| candidate_to_native.contains_key(candidate))
        .filter_map(|(identity, candidate)| {
            let candidate = candidates[*candidate];
            let parameters = candidate
                .function
                .params
                .iter()
                .map(|parameter| {
                    native_type_with_constructors(
                        parameter.core_ty.as_ref(),
                        &parameter.ty,
                        constructors,
                    )
                })
                .collect::<Option<Vec<_>>>()?;
            let result = native_return_type_with_constructors(candidate.function, constructors)?;
            Some((
                identity.clone(),
                NativeCallableShape {
                    id: super::super::stable_export_id(
                        &candidate.core.module,
                        &candidate.function.name,
                        candidate.function.arity,
                    ),
                    parameters,
                    result,
                },
            ))
        })
        .collect()
}
