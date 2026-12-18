//! Typed selection of explicitly imported function families before ABI admission.

use super::*;

/// Qualifies selected imports before whole-module import admission, including
/// a single explicit provider that shares a name with a whole-module import.
/// Multiple selected providers are resolved by their checked argument types.
pub(crate) fn resolve(cores: &mut [CoreModule]) -> NativeIrResult<()> {
    let mut groups = HashMap::<OverloadKey, Vec<OverloadCandidate>>::new();
    let mut intrinsic_signatures = HashMap::new();
    for caller in cores.iter() {
        for import in &caller.selected_function_imports {
            let Some(provider) = cores.iter().find(|core| core.module == import.module) else {
                continue;
            };
            let intrinsic_functions = intrinsic_signatures
                .entry(provider.module.clone())
                .or_insert_with(|| {
                    crate::terlan_typeck::core_interface::lower_core_functions(&provider.interface)
                        .into_iter()
                        .filter(|function| {
                            crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic(
                                &provider.module,
                                &function.name,
                                function.arity,
                            )
                            .is_some()
                                && !provider.functions.iter().any(|body| {
                                    body.name == function.name && body.arity == function.arity
                                })
                        })
                        .collect::<Vec<_>>()
                });
            for function in provider
                .functions
                .iter()
                .chain(intrinsic_functions.iter())
                .filter(|function| function.public && function.name == import.function)
            {
                if caller
                    .functions
                    .iter()
                    .any(|local| local.name == import.local_name && local.arity == function.arity)
                {
                    continue;
                }
                let Some(parameters) = function
                    .params
                    .iter()
                    .map(|param| param.core_ty.clone())
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                let Some(result) = function.core_return_type.clone() else {
                    continue;
                };
                groups
                    .entry((
                        caller.module.clone(),
                        import.local_name.clone(),
                        function.arity,
                    ))
                    .or_default()
                    .push(OverloadCandidate {
                        module: provider.module.clone(),
                        selected_import: true,
                        receiver_method: function.receiver_method,
                        private_trait_impl: false,
                        trait_method: false,
                        generic_trait_method: false,
                        arity: function.arity,
                        internal_name: function.name.clone(),
                        parameters,
                        result,
                        generic_params:
                            crate::compiler::native_ir::generic_specialization::generic_parameters(
                                function,
                            ),
                    });
            }
        }
    }
    rewrite_application(cores, &groups)
}
