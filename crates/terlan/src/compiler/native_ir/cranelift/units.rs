//! Independently cacheable Cranelift application object units.

use std::cell::Cell;
use std::collections::HashSet;

use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::ObjectModule;
use sha2::{Digest, Sha256};

use super::super::symbol::{native_continuation_symbol, native_symbol};
use super::super::{NativeCodegenPolicy, NativeFunction, NativeModule, NativeType};
use super::managed::ManagedInventory;
use super::{
    application_functions, define_dispatch, define_image_entry, define_native_function,
    flattened_application, is_suspending, managed_tail_loop_slots, native_signature,
    normalize_tail_component_profiles, object_module, suspension_profile, suspension_value_count,
    validate_callable_shapes, ManagedLayouts, NativeFunctionCatalog, NativeFunctionDefinition,
};

/// Use the same component selection for cache dependencies and data symbols.
fn embedded_components<'a>(
    selected: &'a NativeModule,
    functions: &'a [(&'a NativeModule, &'a super::super::NativeFunction)],
    components: &'a [Vec<usize>],
) -> impl Iterator<Item = &'a Vec<usize>> {
    components.iter().filter(move |members| {
        members
            .iter()
            .any(|&index| std::ptr::eq(functions[index].0, selected))
    })
}

/// The application ABI and tail-call analysis are immutable for one link.
/// Each worker creates its own object, symbols and data using this same plan.
pub(crate) struct NativeUnitPlan<'a> {
    natives: &'a [NativeModule],
    inventory: ManagedInventory,
    embedded: Vec<Option<&'a super::NativeExpr>>,
    functions: Vec<(&'a NativeModule, &'a NativeFunction)>,
    externally_resumable: HashSet<u64>,
    tail_components: Vec<Vec<usize>>,
    function_suspending: Vec<bool>,
    function_transition_counts: Vec<usize>,
    function_managed_returns: Vec<bool>,
    function_parameter_types: Vec<Vec<NativeType>>,
    function_coverage_ids: Vec<u64>,
}

/// NativeIR indexes always refer to the full application. A modular object
/// owns its own IDs, with exports predeclared and imports filled at call sites.
#[derive(Clone, Copy)]
pub(super) enum FunctionIds<'a> {
    Whole(&'a [Option<FuncId>]),
    Unit {
        plan: &'a NativeUnitPlan<'a>,
        ids: &'a [Cell<Option<FuncId>>],
    },
}

impl FunctionIds<'_> {
    /// Resolve only actual calls. Fused recursive edges branch within a
    /// function, so they never require a linker-visible import.
    pub(super) fn resolve(
        self,
        module: &mut ObjectModule,
        index: usize,
    ) -> Result<Option<FuncId>, String> {
        let (plan, ids) = match self {
            Self::Whole(ids) => return Ok(ids.get(index).copied().flatten()),
            Self::Unit { plan, ids } => (plan, ids),
        };
        if plan.embedded.get(index).is_some_and(Option::is_some) {
            return Ok(None);
        }
        let Some(slot) = ids.get(index) else {
            return Ok(None);
        };
        if let Some(id) = slot.get() {
            return Ok(Some(id));
        }
        let (owner, function) = plan.functions[index];
        let signature = native_signature(
            function.arity,
            plan.function_suspending[index],
            plan.function_transition_counts[index],
            module.target_config().pointer_type(),
        );
        let id = module
            .declare_function(
                &native_symbol(&owner.name, &function.name, function.arity),
                Linkage::Import,
                &signature,
            )
            .map_err(|error| format!("error[cranelift.declare]: {error}"))?;
        slot.set(Some(id));
        Ok(Some(id))
    }
}

impl<'a> NativeUnitPlan<'a> {
    /// Validate before accepting any cached unit, including on an all-hit build.
    pub(crate) fn new(
        natives: &'a [NativeModule],
    ) -> Result<Self, terlan_runtime_abi::BoundaryError> {
        Self::analyze(natives).map_err(|error| {
            super::super::native_ir_boundary_error("plan native module objects", error)
        })
    }

    fn analyze(natives: &'a [NativeModule]) -> Result<Self, String> {
        if natives.is_empty() {
            return Err(
                "error[cranelift.application]: native application has no modules".to_string(),
            );
        }
        validate_callable_shapes(natives)?;
        super::super::tail_position::validate_recursive_tail_targets(natives)?;
        let application_native = flattened_application("abi", natives);
        let (function_suspending, mut function_transition_counts) =
            suspension_profile(&application_native)?;
        let functions = application_functions(natives);
        let externally_resumable =
            super::super::continuation_sharing::externally_resumable_continuation_ids(natives);
        let function_managed_returns = functions
            .iter()
            .map(|(_, function)| function.return_type.is_managed_reference())
            .collect::<Vec<_>>();
        let function_parameter_types = functions
            .iter()
            .map(|(_, function)| function.params.clone())
            .collect::<Vec<_>>();
        let tail_components = super::super::tail_position::mutual_tail_components(natives);
        normalize_tail_component_profiles(
            &function_suspending,
            &mut function_transition_counts,
            &tail_components,
        )?;
        let function_coverage_ids = functions
            .iter()
            .map(|(_, function)| {
                super::super::coverage_callable_id(
                    &function.source_module,
                    &function.source_function,
                    function.source_arity,
                )
            })
            .collect::<Vec<_>>();

        let embedded = super::completions::embedded_completions(
            &functions,
            &function_suspending,
            &tail_components,
            &externally_resumable,
        );
        Ok(Self {
            embedded,
            natives,
            inventory: ManagedInventory::new(natives)?,
            functions,
            externally_resumable,
            tail_components,
            function_suspending,
            function_transition_counts,
            function_managed_returns,
            function_parameter_types,
            function_coverage_ids,
        })
    }

    /// Include the common call ABI and only the mutual-tail peers embedded in each object.
    pub(crate) fn abi_fingerprints(&self) -> Vec<String> {
        let Self {
            natives,
            functions,
            function_suspending: suspending,
            function_transition_counts: transition_counts,
            tail_components,
            externally_resumable,
            ..
        } = self;
        let mut fingerprint = String::new();
        for (index, (native, function)) in functions.iter().enumerate() {
            fingerprint.push_str(&format!(
                "{}\0{}\0{}\0{}\0{:?}\0{:?}\0{}\0{}\0{}\n",
                native.name,
                function.export_id,
                function.name,
                function.arity,
                function.params,
                function.return_type,
                suspending[index],
                transition_counts[index],
                self.function_coverage_ids[index],
            ));
        }
        let mut resumable_ids = externally_resumable.iter().collect::<Vec<_>>();
        resumable_ids.sort_unstable();
        for continuation_id in resumable_ids {
            fingerprint.push_str(&format!("resume\0{continuation_id}\n"));
        }
        let mut shared = Sha256::new();
        shared.update(fingerprint.as_bytes());
        shared.update((self.inventory.atom_words.len() as u64).to_le_bytes());
        for atom in self.inventory.atom_words.keys() {
            shared.update((atom.len() as u64).to_le_bytes());
            shared.update(atom.as_bytes());
        }
        for entry in &self.inventory.admitted {
            shared.update((entry.len() as u64).to_le_bytes());
            shared.update(entry.as_ref());
        }
        let shared = shared.finalize();
        let mut offset = 0;
        natives
            .iter()
            .map(|native| {
                let mut key = Sha256::new();
                key.update(shared);
                // A caller in another unit can require a previously local
                // completion to regain a symbol without changing its body.
                let end = offset + native.functions.len();
                for (index, entry) in self.embedded[offset..end].iter().enumerate() {
                    if entry.is_some() {
                        key.update(b"inline");
                        key.update((index as u64).to_le_bytes());
                    }
                }
                offset = end;
                for component in embedded_components(native, functions, tail_components) {
                    key.update((component.len() as u64).to_le_bytes());
                    for &member in component {
                        key.update((member as u64).to_le_bytes());
                        // The unit's own implementation is already independently keyed.
                        if !std::ptr::eq(functions[member].0, native) {
                            key.update(super::super::fingerprint::body_digest(
                                &functions[member].1.body,
                            ));
                        }
                    }
                }
                key.finalize().iter().map(|b| format!("{b:02x}")).collect()
            })
            .collect()
    }

    /// Define the selected module and import only its direct call targets.
    pub(crate) fn emit_module(
        &self,
        application: &str,
        module_index: usize,
        policy: NativeCodegenPolicy,
    ) -> Result<Vec<u8>, terlan_runtime_abi::BoundaryError> {
        self.module_object(application, module_index, policy)
            .map_err(|error| {
                super::super::native_ir_boundary_error("emit native module object", error)
            })
    }

    fn module_object(
        &self,
        application: &str,
        module_index: usize,
        policy: NativeCodegenPolicy,
    ) -> Result<Vec<u8>, String> {
        let Self {
            natives,
            inventory,
            embedded,
            functions,
            externally_resumable,
            tail_components,
            function_suspending,
            function_transition_counts,
            function_managed_returns,
            function_parameter_types,
            function_coverage_ids,
        } = self;
        let selected = natives.get(module_index).ok_or_else(|| {
            format!(
                "error[cranelift.module_index]: native module index {module_index} is out of range"
            )
        })?;
        let mut module = object_module(&format!("{application}.{}", selected.name), policy)?;
        let pointer = module.target_config().pointer_type();
        let peers = embedded_components(selected, functions, tail_components)
            .flatten()
            .filter(|&&index| !std::ptr::eq(functions[index].0, selected))
            .map(|&index| &functions[index].1.body);
        let bodies = selected
            .functions
            .iter()
            .map(|function| &function.body)
            .chain(
                selected
                    .continuations
                    .iter()
                    .map(|continuation| &continuation.body),
            )
            .chain(peers);
        let managed_layouts = ManagedLayouts::declare_bodies(&mut module, inventory, bodies)?;
        let ids = vec![Cell::new(None); functions.len()];
        let mut exports = Vec::with_capacity(selected.functions.len());
        for (index, (native, function)) in functions.iter().enumerate() {
            if !std::ptr::eq(*native, selected) || embedded[index].is_some() {
                continue;
            }
            let signature = native_signature(
                function.arity,
                function_suspending[index],
                function_transition_counts[index],
                pointer,
            );
            let id = module
                .declare_function(
                    &native_symbol(&native.name, &function.name, function.arity),
                    Linkage::Export,
                    &signature,
                )
                .map_err(|error| format!("error[cranelift.declare]: {error}"))?;
            ids[index].set(Some(id));
            exports.push((index, id, signature));
        }
        let function_ids = FunctionIds::Unit {
            plan: self,
            ids: &ids,
        };
        for (index, id, signature) in exports {
            let (native, function) = functions[index];
            let tail_component = tail_components
                .iter()
                .find(|component| component.binary_search(&index).is_ok());
            let managed_loop_slots = managed_tail_loop_slots(
                &function.params,
                tail_component.map(Vec::as_slice),
                functions,
            );
            let tail_component_bodies = tail_component.map(|component| {
                component
                    .iter()
                    .map(|member| {
                        (
                            *member,
                            functions[*member].1.arity,
                            &functions[*member].1.body,
                        )
                    })
                    .collect::<Vec<_>>()
            });
            define_native_function(
                &mut module,
                NativeFunctionDefinition {
                    id,
                    coverage_id: function_coverage_ids[index],
                    self_function: Some(index),
                    tail_component_bodies: tail_component_bodies.as_deref(),
                    signature: &signature,
                    body: &function.body,
                    managed_loop_slots: &managed_loop_slots,
                },
                NativeFunctionCatalog {
                    ids: function_ids,
                    embedded,
                    coverage_ids: function_coverage_ids,
                    parameter_types: function_parameter_types,
                    suspending: function_suspending,
                    transition_counts: function_transition_counts,
                    managed_returns: function_managed_returns,
                    managed_layouts: &managed_layouts,
                },
            )
            .map_err(|error| {
                format!(
                    "{error}; while defining unit `{}.{}` at application index {index}",
                    native.name, function.name
                )
            })?;
        }
        for continuation in &selected.continuations {
            if !externally_resumable.contains(&continuation.id) {
                continue;
            }
            let transition_count =
                suspension_value_count(&continuation.body, function_transition_counts);
            let suspending = is_suspending(&continuation.body, function_suspending);
            let signature = native_signature(
                continuation.params.len(),
                suspending,
                transition_count,
                pointer,
            );
            let id = module
                .declare_function(
                    &native_continuation_symbol(continuation.id),
                    Linkage::Export,
                    &signature,
                )
                .map_err(|error| format!("error[cranelift.continuation_declare]: {error}"))?;
            let managed_loop_slots = continuation
                .params
                .iter()
                .map(|parameter| parameter.is_managed_reference())
                .collect::<Vec<_>>();
            define_native_function(
                &mut module,
                NativeFunctionDefinition {
                    id,
                    coverage_id: super::super::coverage_callable_id(
                        &continuation.source_module,
                        &continuation.source_function,
                        continuation.source_arity,
                    ),
                    self_function: None,
                    tail_component_bodies: None,
                    signature: &signature,
                    body: &continuation.body,
                    managed_loop_slots: &managed_loop_slots,
                },
                NativeFunctionCatalog {
                    ids: function_ids,
                    embedded,
                    coverage_ids: function_coverage_ids,
                    parameter_types: function_parameter_types,
                    suspending: function_suspending,
                    transition_counts: function_transition_counts,
                    managed_returns: function_managed_returns,
                    managed_layouts: &managed_layouts,
                },
            )
            .map_err(|error| {
                format!(
                    "{error}; while defining continuation {} in unit `{}`",
                    continuation.id, selected.name
                )
            })?;
        }
        module
            .finish()
            .emit()
            .map_err(|error| format!("error[cranelift.emit]: {error}"))
    }

    /// Import the same normalized signatures used to define the module functions.
    pub(crate) fn emit_dispatch(
        &self,
        application: &str,
        policy: NativeCodegenPolicy,
    ) -> Result<Vec<u8>, terlan_runtime_abi::BoundaryError> {
        self.dispatch_object(application, policy).map_err(|error| {
            super::super::native_ir_boundary_error("emit native dispatch object", error)
        })
    }

    fn dispatch_object(
        &self,
        application: &str,
        policy: NativeCodegenPolicy,
    ) -> Result<Vec<u8>, String> {
        let Self {
            functions,
            externally_resumable,
            function_suspending,
            function_transition_counts,
            ..
        } = self;
        let natives = self.natives;
        let mut module = object_module(&format!("{application}.dispatch"), policy)?;
        let pointer = module.target_config().pointer_type();
        let mut dispatch_functions = Vec::new();
        for (index, (native, function)) in functions.iter().enumerate() {
            if super::super::is_materialized_continuation_module(native) {
                continue;
            }
            let signature = native_signature(
                function.arity,
                function_suspending[index],
                function_transition_counts[index],
                pointer,
            );
            let id = module
                .declare_function(
                    &native_symbol(&native.name, &function.name, function.arity),
                    Linkage::Import,
                    &signature,
                )
                .map_err(|error| format!("error[cranelift.dispatch_import]: {error}"))?;
            dispatch_functions.push((
                function.export_id,
                function.arity,
                id,
                function_transition_counts[index],
                function_suspending[index],
            ));
        }
        for native in natives {
            for continuation in &native.continuations {
                if !externally_resumable.contains(&continuation.id) {
                    continue;
                }
                let transition_count =
                    suspension_value_count(&continuation.body, function_transition_counts);
                let suspending = is_suspending(&continuation.body, function_suspending);
                let signature = native_signature(
                    continuation.params.len(),
                    suspending,
                    transition_count,
                    pointer,
                );
                let id = module
                    .declare_function(
                        &native_continuation_symbol(continuation.id),
                        Linkage::Import,
                        &signature,
                    )
                    .map_err(|error| format!("error[cranelift.dispatch_import]: {error}"))?;
                dispatch_functions.push((
                    continuation.id,
                    continuation.params.len(),
                    id,
                    transition_count,
                    suspending,
                ));
            }
        }
        define_dispatch(&mut module, &dispatch_functions)?;
        define_image_entry(&mut module)?;
        module
            .finish()
            .emit()
            .map_err(|error| format!("error[cranelift.emit]: {error}"))
    }
}
