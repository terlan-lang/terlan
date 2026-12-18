//! Per-module managed metadata assembly after function lowering.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use super::super::*;
use super::support::trace_native_aot;

use crate::runtime::native_image::managed::{
    decode_aggregate_layout, ManagedAggregateDescriptor, ManagedAggregateKind, SemanticTypeId,
};

/// Seed with constructor descriptors first. A less specific expression
/// layout can have a different display name for the same semantic variant.
#[derive(Default)]
struct LayoutVariants(HashSet<(SemanticTypeId, ManagedAggregateKind, Option<u32>)>);

impl LayoutVariants {
    fn insert(&mut self, descriptor: &ManagedAggregateDescriptor) -> bool {
        self.0.insert((
            descriptor.managed().semantic_id(),
            descriptor.kind(),
            descriptor.discriminant(),
        ))
    }

    fn merge(
        &mut self,
        layouts: &mut Vec<Arc<[u8]>>,
        additions: Vec<Arc<[u8]>>,
    ) -> Result<(), super::super::super::NativeIrError> {
        for encoded in additions {
            let descriptor = decode_aggregate_layout(&encoded)
                .map_err(|error| format!("error[native_ir.managed_layout]: {error}"))?;
            if self.insert(&descriptor) {
                layouts.push(encoded);
            }
        }
        Ok(())
    }
}

/// Closes one non-empty lowered module over every managed layout reachable
/// from its selected functions and checked native-package boundaries.
pub(super) struct ModuleAssemblyContext<'a, 'candidate> {
    pub(super) started: Instant,
    pub(super) core: &'a CoreModule,
    pub(super) candidates: &'a [Candidate<'candidate>],
    pub(super) indices: &'a [usize],
    pub(super) constructor_layouts: &'a super::super::super::constructors::ApplicationLayouts,
    pub(super) atoms: &'a [String],
}

pub(super) fn assemble_native_module(
    context: ModuleAssemblyContext<'_, '_>,
    functions: Vec<super::super::super::NativeFunction>,
    continuations: Vec<NativeContinuation>,
) -> Result<Option<NativeModule>, super::super::super::NativeIrError> {
    let ModuleAssemblyContext {
        started,
        core,
        candidates,
        indices,
        constructor_layouts,
        atoms,
    } = context;
    if functions.is_empty() {
        return Ok(None);
    }
    trace_native_aot(
        started,
        "module-functions",
        format_args!(
            "module={} functions={} continuations={}",
            core.module,
            functions.len(),
            continuations.len()
        ),
    );
    let selected_candidates = || indices.iter().map(|&index| &candidates[index]);
    let inferred_dynamic_returns = selected_candidates()
        .filter_map(|candidate| {
            super::super::super::dynamic_return::inferred_dynamic_return_type(candidate.function)
        })
        .collect::<Vec<_>>();
    let candidate_types = || {
        selected_candidates().flat_map(|candidate| {
            candidate
                .function
                .params
                .iter()
                .filter_map(|parameter| parameter.core_ty.as_ref())
                .chain(candidate.function.core_return_type.iter())
        })
    };
    // Specialization can leave only positional constructor fields. The
    // resolved signature also determines the element identity of a list.
    // Inventory that layout alongside the Core representations used by
    // intermediate expressions, including signatures of lifted callbacks.
    let resolved_types = candidate_types()
        .filter_map(|ty| {
            super::super::super::structured_case::canonical_boundary_variant(
                ty,
                &constructor_layouts[&core.module],
            )
        })
        .collect::<Vec<_>>();
    let candidate_expressions = || {
        selected_candidates()
            .flat_map(|candidate| &candidate.function.clauses)
            .filter_map(|clause| clause.body.core_expr.as_ref())
    };

    let mut variants = LayoutVariants::default();
    let mut managed_layouts = constructor_layouts[&core.module]
        .iter()
        .map(|((identity, arity), layout)| {
            if let NativeType::ManagedRef(expected) = layout.result {
                let actual = layout.descriptor.managed().semantic_id();
                if actual != expected {
                    return Err(format!(
                        "error[native_ir.constructor_semantic]: `{identity}/{arity}` result semantic does not match its managed descriptor"
                    ));
                }
            }
            variants.insert(&layout.descriptor);
            Ok(layout.encoded_layout.clone())
        })
        .collect::<Result<Vec<_>, String>>()?;
    variants.merge(
        &mut managed_layouts,
        managed_aggregate_layouts(candidate_types().chain(resolved_types.iter()))?,
    )?;
    variants.merge(
        &mut managed_layouts,
        managed_aggregate_layouts(inferred_dynamic_returns.iter())?,
    )?;
    variants.merge(
        &mut managed_layouts,
        managed_expression_layouts(candidate_expressions())?,
    )?;
    let mut lowered_encodings = Vec::new();
    for function in &functions {
        function
            .body
            .collect_managed_encodings(&mut lowered_encodings);
    }
    for continuation in &continuations {
        continuation
            .body
            .collect_managed_encodings(&mut lowered_encodings);
    }
    // Lowered bodies also contain collection encodings. Only aggregate
    // descriptors belong in the aggregate layout table.
    for encoded in lowered_encodings {
        if let Ok(descriptor) = decode_aggregate_layout(&encoded) {
            if variants.insert(&descriptor) {
                managed_layouts.push(encoded);
            }
        }
    }
    managed_layouts.extend(native_handle_layouts(core)?);
    managed_layouts.extend(native_transparent_record_layouts(core)?);
    managed_layouts.sort_by(|left, right| left.as_ref().cmp(right.as_ref()));
    managed_layouts.dedup_by(|left, right| left.as_ref() == right.as_ref());

    let mut managed_collections = Vec::new();
    for candidate in selected_candidates() {
        let function = candidate.function;
        let types = function
            .params
            .iter()
            .filter_map(|parameter| parameter.core_ty.as_ref())
            .chain(function.core_return_type.iter());
        managed_collections.extend(managed_collection_layouts(types).map_err(|error| {
            format!(
                "{error}; while inventorying signature of `{}/{}`",
                function.name, function.arity
            )
        })?);
        let expressions = function
            .clauses
            .iter()
            .filter_map(|clause| clause.body.core_expr.as_ref());
        managed_collections.extend(managed_expression_collection_layouts(expressions).map_err(
            |error| {
                format!(
                    "{error}; while inventorying body of `{}/{}`",
                    function.name, function.arity
                )
            },
        )?);
    }
    managed_collections.extend(managed_collection_layouts(
        inferred_dynamic_returns.iter().chain(resolved_types.iter()),
    )?);
    managed_collections.sort_by(|left, right| left.as_ref().cmp(right.as_ref()));
    managed_collections.dedup_by(|left, right| left.as_ref() == right.as_ref());

    Ok(Some(NativeModule {
        name: core.module.clone(),
        functions,
        continuations,
        managed_layouts,
        managed_collections,
        atoms: atoms.to_vec(),
    }))
}

/// Installs closure metadata, validates every completion destination, and
/// performs the final application-wide tail/continuation transformations.
pub(super) struct ApplicationFinalizationContext<'a> {
    pub(super) started: Instant,
    pub(super) atoms: &'a [String],
    pub(super) call_profiles: &'a HashMap<usize, ComposedCallProfile>,
    pub(super) function_labels: &'a HashMap<usize, String>,
    pub(super) suspending_native: &'a HashSet<usize>,
    pub(super) suspending_targets: &'a [String],
}

pub(super) fn finalize_native_application(
    context: ApplicationFinalizationContext<'_>,
    mut modules: Vec<NativeModule>,
    mut lifted_functions: Vec<super::super::super::NativeFunction>,
) -> Result<Vec<NativeModule>, super::super::super::NativeIrError> {
    let ApplicationFinalizationContext {
        started,
        atoms,
        call_profiles,
        function_labels,
        suspending_native,
        suspending_targets,
    } = context;
    if !lifted_functions.is_empty() {
        // Lifted callbacks from every source module share one synthetic native
        // module. Their local factory names can therefore coincide even though
        // their application-wide export identities are distinct. Include the
        // already collision-checked export identity in the emitted symbol name
        // without changing callable dispatch or source provenance.
        for function in &mut lifted_functions {
            function.name = format!("{}__{:016x}", function.name, function.export_id);
        }
        let mut managed_layouts = modules
            .iter()
            .flat_map(|module| module.managed_layouts.iter().cloned())
            .collect::<Vec<_>>();
        managed_layouts.sort_by(|left, right| left.as_ref().cmp(right.as_ref()));
        managed_layouts.dedup_by(|left, right| left.as_ref() == right.as_ref());
        let mut managed_collections = modules
            .iter()
            .flat_map(|module| module.managed_collections.iter().cloned())
            .collect::<Vec<_>>();
        managed_collections.sort_by(|left, right| left.as_ref().cmp(right.as_ref()));
        managed_collections.dedup_by(|left, right| left.as_ref() == right.as_ref());
        modules.push(NativeModule {
            name: "$terlan.closures".to_string(),
            functions: lifted_functions,
            continuations: Vec::new(),
            managed_layouts,
            managed_collections,
            atoms: atoms.to_vec(),
        });
    }
    let mut destination_capture_counts = call_profiles
        .values()
        .flat_map(|profile| {
            profile
                .continuations
                .iter()
                .map(|continuation| (continuation.id, continuation.params.len()))
        })
        .collect::<HashMap<_, _>>();
    destination_capture_counts.extend(modules.iter().flat_map(|module| {
        module
            .continuations
            .iter()
            .map(|continuation| (continuation.id, continuation.params.len()))
    }));
    for module in &modules {
        for function in &module.functions {
            super::super::super::call_composition::validate_call_then_contracts_with_destinations(
                &function.body,
                call_profiles,
                function_labels,
                &destination_capture_counts,
            )
            .map_err(|error| {
                format!(
                    "error[native_ir.call_then_contract]: {error}; in `{}.{}/{}`",
                    function.source_module, function.source_function, function.source_arity
                )
            })?;
        }
        for continuation in &module.continuations {
            super::super::super::call_composition::validate_call_then_contracts_with_destinations(
                &continuation.body,
                call_profiles,
                function_labels,
                &destination_capture_counts,
            )
            .map_err(|error| {
                format!(
                    "error[native_ir.call_then_contract]: {error}; in continuation {} for `{}.{}/{}`",
                    continuation.id,
                    continuation.source_module,
                    continuation.source_function,
                    continuation.source_arity
                )
            })?;
        }
    }
    super::super::super::tail_position::validate_recursive_tail_targets(&modules)?;
    super::super::super::tail_position::install_reduction_continuations(&mut modules)?;
    super::super::super::tail_position::lower_recursive_tail_calls(&mut modules);
    super::super::super::tail_position::attach_installed_reduction_yields(&mut modules);
    super::super::super::application_admission::validate_continuation_graph(&modules)
        .map_err(|error| format!("{error}; before application continuation sharing"))?;
    super::super::super::continuation_sharing::materialize_shared_continuations(&mut modules)?;
    super::super::super::tail_position::lower_recursive_tail_calls(&mut modules);
    super::super::super::tail_position::attach_installed_reduction_yields(&mut modules);
    if let Some(filter) = std::env::var_os("TERLAN_NATIVE_AOT_DUMP_FUNCTION") {
        let filter = filter.to_string_lossy();
        for module in &modules {
            for function in &module.functions {
                if function.name.contains(filter.as_ref())
                    || function.source_function.contains(filter.as_ref())
                {
                    eprintln!(
                        "native-ir {}.{}({:?}) -> {:?}: {:#?}",
                        module.name,
                        function.name,
                        function.params,
                        function.return_type,
                        function.body
                    );
                }
            }
        }
    }
    if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() {
        let tail_components = super::super::super::tail_position::mutual_tail_components(&modules);
        let largest = tail_components.iter().map(Vec::len).max().unwrap_or(0);
        let members = tail_components.iter().map(Vec::len).sum::<usize>();
        trace_native_aot(
            started,
            "tail-components",
            format_args!(
                "recursive-components={} recursive-functions={members} largest-component={largest}",
                tail_components.len()
            ),
        );
    }
    trace_native_aot(
        started,
        "continuations-shared",
        format_args!(
            "modules={} functions={} continuations={}",
            modules.len(),
            modules
                .iter()
                .map(|module| module.functions.len())
                .sum::<usize>(),
            modules
                .iter()
                .map(|module| module.continuations.len())
                .sum::<usize>()
        ),
    );
    validate_composed_suspending_calls(&modules, suspending_native, suspending_targets)?;
    super::super::super::recursive_suspension::defer_recursive_calls(&mut modules)
        .map_err(|error| error.to_string())?;
    let actual_suspending =
        super::super::super::cranelift::application_suspending_functions(&modules)?;
    let actual_targets = modules
        .iter()
        .flat_map(|module| &module.functions)
        .enumerate()
        .filter(|(index, _)| actual_suspending.contains(index))
        .map(|(index, function)| {
            format!(
                "{index}={}.{}:{}",
                function.source_module, function.source_function, function.source_arity
            )
        })
        .collect::<Vec<_>>();
    validate_composed_suspending_calls(&modules, &actual_suspending, &actual_targets)?;
    Ok(modules)
}

/// Reject duplicate export IDs across independently lowered module chunks.
pub(super) fn merge_export_ids(
    seen: &mut HashSet<u64>,
    local: Vec<u64>,
    module: &str,
) -> Result<(), String> {
    for id in local {
        if !seen.insert(id) {
            return Err(format!(
                "error[native_ir.export_identity]: module `{module}` duplicates export identity {id}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::native_image::managed::encode_aggregate_layout;

    #[test]
    fn layout_index_preserves_authoritative_variants_and_rejects_invalid_bytes() {
        let variant = |name: &str, tag| {
            ManagedAggregateDescriptor::constructor("sample.State", name, tag, 2, vec![]).unwrap()
        };
        let encode = |layout: &ManagedAggregateDescriptor| -> Arc<[u8]> {
            encode_aggregate_layout(layout).unwrap().into()
        };
        let first = variant("Empty", 0);
        let original = encode(&first);
        let second = encode(&variant("Ready", 1));
        let mut variants = LayoutVariants::default();
        assert!(variants.insert(&first));
        let mut layouts = vec![original.clone()];
        variants
            .merge(
                &mut layouts,
                vec![encode(&variant("Inferred", 0)), second.clone()],
            )
            .unwrap();
        variants.merge(&mut layouts, vec![second.clone()]).unwrap();
        assert_eq!(layouts, [original, second]);
        assert!(variants
            .merge(&mut layouts, vec![Arc::from([0u8])])
            .is_err());
    }
}
