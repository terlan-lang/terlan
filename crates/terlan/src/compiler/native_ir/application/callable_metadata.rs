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
    constructor_layouts: &super::super::constructors::ApplicationLayouts,
    core_types: &HashMap<usize, Arc<CoreType>>,
    suspending: &HashSet<usize>,
) -> Result<HashMap<&'a str, ModuleLoweringEnvironment>, String> {
    // Providers can contribute aliases and layouts without ever emitting a
    // function. Only selected candidates consume a lowering environment.
    let owners = candidate_to_native
        .keys()
        .map(|&index| candidates[index].core.module.as_str())
        .collect::<HashSet<_>>();
    let mut modules = cores
        .iter()
        .map(|core| core.module.as_str())
        .filter(|module| owners.contains(module))
        .map(|module| (module, ModuleLoweringEnvironment::default()))
        .collect::<Vec<_>>();
    crate::compiler_workers::for_each_mut(
        "native-callable-metadata",
        &mut modules,
        16,
        |(module, environment)| {
            let resolver = &candidate_resolvers[*module];
            let constructors = &constructor_layouts[*module];
            let results =
                native_function_types(resolver, candidate_to_native, candidates, constructors);
            let shapes = native_callable_shapes(resolver, &results, candidates, constructors);
            *environment = (
                native_resolver(resolver, candidate_to_native),
                results,
                native_function_core_types(resolver, candidate_to_native, core_types),
                shapes,
                resolved_names(resolver, suspending),
            );
            Ok(())
        },
    )?;
    Ok(modules.into_iter().collect())
}

pub(super) fn selected_module_candidate_indices(
    cores: &[&CoreModule],
    candidates: &[Candidate<'_>],
    selected: &[bool],
) -> Vec<Vec<usize>> {
    let mut by_module = HashMap::<&str, Vec<usize>>::new();
    for (index, candidate) in candidates.iter().enumerate() {
        if selected[index] {
            by_module
                .entry(candidate.core.module.as_str())
                .or_default()
                .push(index);
        }
    }
    cores
        .iter()
        .map(|core| {
            by_module
                .get(core.module.as_str())
                .cloned()
                .unwrap_or_default()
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
    results: &HashMap<CallIdentity, NativeType>,
    candidates: &[Candidate<'_>],
    constructors: &super::super::constructors::NativeConstructorLayouts,
) -> HashMap<CallIdentity, NativeCallableShape> {
    resolver
        .iter()
        .filter_map(|(identity, candidate)| {
            let result = *results.get(identity)?;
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
