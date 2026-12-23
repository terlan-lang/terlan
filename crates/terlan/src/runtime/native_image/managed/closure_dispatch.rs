//! Admitted image-local dispatch for pointer-free managed closures.

use std::collections::{BTreeMap, BTreeSet};

use crate::runtime::native_image::{TvmBoundaryType, TvmCallableDescriptor};

use super::closures::{
    managed_semantic_id, validate_scalar_capture, MAX_CLOSURE_CAPTURES, MAX_CLOSURE_PARAMETERS,
    MAX_CLOSURE_RESULTS,
};
use super::{
    ActorHeap, ManagedClosure, ManagedClosureDescriptor, ManagedClosureImageGeneration,
    ManagedClosureView, ManagedLayoutRegistry, ManagedMemoryError, SemanticTypeId, TvmRef,
};

/// Closed callable membership admitted with one sealed executable generation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedClosureDispatchTable {
    generation: ManagedClosureImageGeneration,
    callables: BTreeMap<u64, TvmCallableDescriptor>,
    signatures: BTreeSet<SemanticTypeId>,
}

impl ManagedClosureDispatchTable {
    /// Admits a sorted, unique, bounded callable table for one exact generation.
    pub fn admit(
        generation: ManagedClosureImageGeneration,
        callables: &[TvmCallableDescriptor],
    ) -> Result<Self, ManagedMemoryError> {
        let mut admitted = BTreeMap::new();
        let mut signatures = BTreeSet::new();
        let mut previous = None;
        for callable in callables {
            if callable.id == 0
                || previous.is_some_and(|id| id >= callable.id)
                || callable.parameters.len() > MAX_CLOSURE_PARAMETERS
                || callable.results.len() != MAX_CLOSURE_RESULTS
                || callable.captures.len() > MAX_CLOSURE_CAPTURES
                || callable
                    .parameters
                    .iter()
                    .chain(&callable.results)
                    .chain(&callable.captures)
                    .any(|boundary_type| matches!(boundary_type, TvmBoundaryType::Json))
            {
                return Err(ManagedMemoryError::InvalidClosure);
            }
            previous = Some(callable.id);
            signatures.insert(ManagedClosureDescriptor::semantic_id_for_signature(
                &callable.parameters,
                &callable.results,
            )?);
            admitted.insert(callable.id, callable.clone());
        }
        Ok(Self {
            generation,
            callables: admitted,
            signatures,
        })
    }

    /// Returns the generation whose sealed descriptor owns this table.
    pub fn generation(&self) -> ManagedClosureImageGeneration {
        self.generation
    }

    /// Identifies closure-valued fields without probing unrelated managed objects.
    pub(crate) fn contains_signature(&self, semantic: SemanticTypeId) -> bool {
        self.signatures.contains(&semantic)
    }

    /// Authenticates an owned closure descriptor before allocating or invoking it.
    pub(crate) fn validate_descriptor(
        &self,
        descriptor: &ManagedClosureDescriptor,
        capture_count: usize,
    ) -> Result<&TvmCallableDescriptor, ManagedMemoryError> {
        if descriptor.generation() != self.generation {
            return Err(ManagedMemoryError::StaleClosureGeneration);
        }
        let callable = self
            .callables
            .get(&descriptor.callable_id())
            .ok_or(ManagedMemoryError::UnknownClosureCallable)?;
        if descriptor.parameters() != callable.parameters
            || descriptor.results() != callable.results
        {
            return Err(ManagedMemoryError::ClosureSignatureMismatch);
        }
        if descriptor.captures() != callable.captures || capture_count != callable.captures.len() {
            return Err(ManagedMemoryError::ClosureCaptureMismatch);
        }
        Ok(callable)
    }

    pub(crate) fn callable(&self, id: u64) -> Option<&TvmCallableDescriptor> {
        self.callables.get(&id)
    }

    /// Builds an allocation descriptor only for a callable admitted by this image.
    pub fn closure_descriptor(
        &self,
        callable_id: u64,
    ) -> Result<ManagedClosureDescriptor, ManagedMemoryError> {
        let callable = self
            .callables
            .get(&callable_id)
            .ok_or(ManagedMemoryError::UnknownClosureCallable)?;
        ManagedClosureDescriptor::new(
            self.generation,
            callable.id,
            callable.parameters.clone(),
            callable.results.clone(),
            callable.captures.clone(),
        )
    }

    /// Resolves a decoded closure through exact generation, signature, and capture checks.
    pub fn resolve(
        &self,
        closure: &ManagedClosureView,
        generation: ManagedClosureImageGeneration,
        parameters: &[TvmBoundaryType],
        results: &[TvmBoundaryType],
    ) -> Result<ManagedClosureTarget, ManagedMemoryError> {
        if generation != self.generation || closure.generation != self.generation {
            return Err(ManagedMemoryError::StaleClosureGeneration);
        }
        let callable = self
            .callables
            .get(&closure.callable_id)
            .ok_or(ManagedMemoryError::UnknownClosureCallable)?;
        closure.validate_invocation(generation, parameters, results)?;
        if callable.parameters != parameters || callable.results != results {
            return Err(ManagedMemoryError::ClosureSignatureMismatch);
        }
        if callable.captures != closure.capture_types {
            return Err(ManagedMemoryError::ClosureCaptureMismatch);
        }
        Ok(ManagedClosureTarget {
            callable_id: callable.id,
            parameter_count: callable.parameters.len(),
            capture_count: callable.captures.len(),
        })
    }
}

/// Validated image-local native target without a code pointer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ManagedClosureTarget {
    callable_id: u64,
    parameter_count: usize,
    capture_count: usize,
}

impl ManagedClosureTarget {
    /// Returns the image-local callable identifier.
    pub fn callable_id(self) -> u64 {
        self.callable_id
    }

    /// Returns the number of caller-supplied parameters.
    pub fn parameter_count(self) -> usize {
        self.parameter_count
    }

    /// Returns the number of words captured by the closure.
    pub fn capture_count(self) -> usize {
        self.capture_count
    }
}

/// Fully validated dispatch request passed to the existing image dispatch symbol.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedClosureInvocation {
    target: ManagedClosureTarget,
    words: Vec<i64>,
}

impl ManagedClosureInvocation {
    /// Returns the validated image-local dispatch target.
    pub fn target(&self) -> ManagedClosureTarget {
        self.target
    }

    /// Captures followed by caller arguments in the lifted function's ABI order.
    pub fn words(&self) -> &[i64] {
        &self.words
    }
}

impl ActorHeap {
    /// Validates and prepares one managed closure call before native dispatch.
    pub fn prepare_closure_invocation(
        &self,
        closure: TvmRef<ManagedClosure>,
        table: &ManagedClosureDispatchTable,
        generation: ManagedClosureImageGeneration,
        parameter_types: &[TvmBoundaryType],
        parameter_words: &[i64],
        result_types: &[TvmBoundaryType],
    ) -> Result<ManagedClosureInvocation, ManagedMemoryError> {
        self.prepare_closure_call(
            closure,
            table,
            generation,
            None,
            (parameter_types, parameter_words),
            result_types,
        )
    }

    /// Image dispatch also accepts compact, fieldless variants whose exact
    /// identity can be checked against this image's admitted layouts.
    pub(crate) fn prepare_closure_call(
        &self,
        closure: TvmRef<ManagedClosure>,
        table: &ManagedClosureDispatchTable,
        generation: ManagedClosureImageGeneration,
        layouts: Option<&ManagedLayoutRegistry>,
        parameters: (&[TvmBoundaryType], &[i64]),
        result_types: &[TvmBoundaryType],
    ) -> Result<ManagedClosureInvocation, ManagedMemoryError> {
        let (parameter_types, parameter_words) = parameters;
        if parameter_types.len() != parameter_words.len() {
            return Err(ManagedMemoryError::ClosureSignatureMismatch);
        }
        let closure = self.closure_view(closure)?;
        let target = table.resolve(&closure, generation, parameter_types, result_types)?;
        for (boundary_type, word) in parameter_types.iter().zip(parameter_words) {
            // A resumed parameter may still be a compact nullary variant.
            // Captures below are traced slots and must remain real references.
            if let (Some(layouts), TvmBoundaryType::Managed(identity)) = (layouts, boundary_type) {
                if super::operation_abi::is_immediate_union_word(*word) {
                    super::operation_abi::immediate_variant(
                        layouts,
                        SemanticTypeId::from_bytes(*identity),
                        *word,
                    )?;
                    continue;
                }
            }
            self.validate_closure_word(boundary_type, *word)?;
        }
        for (boundary_type, word) in closure.capture_types.iter().zip(&closure.capture_words) {
            self.validate_closure_word(boundary_type, *word)?;
        }
        let mut words = Vec::with_capacity(closure.capture_words.len() + parameter_words.len());
        words.extend_from_slice(&closure.capture_words);
        words.extend_from_slice(parameter_words);
        Ok(ManagedClosureInvocation { target, words })
    }

    fn validate_closure_word(
        &self,
        boundary_type: &TvmBoundaryType,
        word: i64,
    ) -> Result<(), ManagedMemoryError> {
        validate_scalar_capture(boundary_type, word)?;
        if let Some(semantic) = managed_semantic_id(boundary_type)? {
            self.validate_abi_reference(u64::from_ne_bytes(word.to_ne_bytes()), semantic)?;
        }
        Ok(())
    }
}
