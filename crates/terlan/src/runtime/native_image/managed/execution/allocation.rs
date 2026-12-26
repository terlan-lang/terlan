//! Managed allocation requests from generated native code.

use super::super::{SemanticTypeId, MANAGED_SEQUENCE_HEADER_BYTES};
use super::*;

/// First failure and its optional source coordinate across a dispatch.
pub(super) type AllocationFailure = (String, Option<(u64, u64)>);

impl ManagedExecutionRuntime {
    /// The first failure across the allocator ABI owns its operation site.
    pub(in super::super) fn retain_allocation_error(&mut self, error: String) {
        self.last_allocation_error.get_or_insert((error, None));
    }

    /// Take the failure and location together, before the next dispatch.
    pub(crate) fn take_located_error(&mut self) -> Option<AllocationFailure> {
        self.last_allocation_error.take()
    }

    #[cfg(test)]
    pub(crate) fn take_allocation_error(&mut self) -> Option<String> {
        self.take_located_error().map(|(message, _)| message)
    }

    /// Budget a sequence and its enclosing result after the actor has parked.
    /// Both the retained external bytes and the aligned object headers count.
    pub(crate) fn sequence_result_budget(&self, owner_id: u64, result: &TvmBoundaryType) -> usize {
        let occupied = self
            .heaps
            .get(&owner_id)
            .map_or(0, ActorHeap::payload_bytes);
        let wrapper = match result {
            TvmBoundaryType::Managed(id) => self
                .layouts
                .layouts(SemanticTypeId::from_bytes(*id))
                .iter()
                .map(|layout| layout.managed().size() + layout.managed().alignment() - 1)
                .max()
                .unwrap_or_default(),
            _ => 0,
        };
        let header = MANAGED_SEQUENCE_HEADER_BYTES;
        self.limits
            .hard_bytes
            .saturating_sub(occupied)
            .saturating_sub(header + std::mem::align_of::<u64>() - 1)
            .saturating_sub(wrapper)
    }
}

/// Performs pointer checks and converts bounded ABI storage into Rust slices.
pub(super) fn managed_allocate_inner(
    context: *mut c_void,
    layout: *const u8,
    layout_len: u64,
    fields: *const i64,
    field_count: u64,
    result: *mut u64,
) -> i32 {
    let Ok(layout_len) = usize::try_from(layout_len) else {
        return MANAGED_ALLOCATION_FAILED_STATUS;
    };
    let Ok(field_count) = usize::try_from(field_count) else {
        return MANAGED_ALLOCATION_FAILED_STATUS;
    };
    if context.is_null()
        || result.is_null()
        || layout.is_null()
        || !(context as *const ManagedAllocationContext).is_aligned()
        || !result.is_aligned()
        || layout_len == 0
        || layout_len > MAX_MANAGED_AGGREGATE_ABI_BYTES
        || field_count > MAX_AGGREGATE_FIELD_WORDS
        || (field_count != 0 && (fields.is_null() || !fields.is_aligned()))
    {
        return MANAGED_ALLOCATION_FAILED_STATUS;
    }
    // SAFETY: The generated caller keeps all bounded buffers and the stack
    // context alive for this synchronous callback. Null and length checks above
    // establish the slice preconditions.
    let (context, layout, fields) = unsafe {
        let context = &mut *context.cast::<ManagedAllocationContext>();
        let layout = std::slice::from_raw_parts(layout, layout_len);
        let fields = if field_count == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(fields, field_count)
        };
        (context, layout, fields)
    };
    // SAFETY: `with_dispatch` created this runtime pointer from an exclusive
    // borrow and does not expose it beyond the synchronous invocation.
    let runtime = unsafe { &mut *context.runtime };
    if let Some(projection) = super::super::operation_abi::decode_projection_operation(layout) {
        let projected = runtime.heap_ref(context.owner_id).and_then(|heap| {
            super::super::operation_abi::execute_projection_operation(
                heap,
                &runtime.layouts,
                projection,
                fields,
            )
            .map_err(|error| {
                // Identify the projection without exposing the record's contents.
                let (expected, index) = projection;
                let actual = fields.first().and_then(|word| {
                    heap.abi_reference_semantic_id(u64::from_ne_bytes(word.to_ne_bytes()))
                        .ok()
                        .map(|(_, semantic)| semantic)
                });
                let describe = |id: SemanticTypeId| {
                    runtime.layouts.layouts(id).first().map_or_else(
                        || format!("{:x?}", id.bytes()),
                        |layout| layout.canonical_type().to_string(),
                    )
                };
                let expected = describe(expected);
                let actual = actual.map(describe).unwrap_or_else(|| "unknown".to_owned());
                format!("error[managed_execution.allocate]: {error}; field {index} of {expected}, received {actual}")
            })
        });
        return match projected {
            Ok(projected) => {
                // SAFETY: non-null caller-owned storage remains live for this
                // synchronous callback and receives one native word.
                unsafe { result.write(projected) };
                0
            }
            Err(error) => {
                runtime.retain_allocation_error(error);
                MANAGED_ALLOCATION_FAILED_STATUS
            }
        };
    }
    let mut invalid_argument = false;
    let allocation = (|| -> Result<(u64, bool), String> {
        let aggregate_descriptor = if layout.starts_with(b"TVMA") {
            if let Some(descriptor) = runtime.layouts.aggregate_for_abi(layout) {
                Some(Arc::clone(descriptor))
            } else if let Some(descriptor) = runtime.fallback_aggregate_layouts.get(layout) {
                Some(Arc::clone(descriptor))
            } else {
                let descriptor = Arc::new(
                    super::super::decode_aggregate_layout(layout)
                        .map_err(|error| error.to_string())?,
                );
                runtime
                    .fallback_aggregate_layouts
                    .insert(layout.to_vec(), Arc::clone(&descriptor));
                Some(descriptor)
            }
        } else {
            None
        };
        let layouts = runtime.layouts.as_ref();
        let closure_dispatch = runtime.closure_dispatch.as_deref();
        let heap = ManagedExecutionRuntime::heap_for_owner(
            &mut runtime.heaps,
            &mut runtime.recycled_heaps,
            runtime.limits,
            context.owner_id,
        )?;
        let reference = heap.with_allocation_transaction(|heap| {
            if super::super::is_closure_allocation(layout) {
                let dispatch = closure_dispatch
                    .ok_or("managed closure allocation has no admitted image dispatch")?;
                super::super::execute_closure_allocation(heap, dispatch, layouts, layout, fields)
                    .map_err(|error| error.to_string())
            } else if super::super::is_managed_operation(layout) {
                super::super::execute_managed_operation(
                    heap,
                    layouts,
                    layout,
                    fields,
                )
                .map_err(|error| {
                    use super::super::ManagedMemoryError;
                    if matches!(error, ManagedMemoryError::StringByteRange { .. }
                        | ManagedMemoryError::StringScalarBoundary { .. }
                        | ManagedMemoryError::NonAsciiByteCandidates)
                    {
                        invalid_argument = true;
                        return error.to_string();
                    }
                    let family = std::str::from_utf8(layout.get(..4).unwrap_or_default())
                        .unwrap_or("invalid");
                    let operation = layout.get(6).copied().unwrap_or_default();
                    let semantic_context = match family {
                        "TVME" => {
                            let expected = layout.get(8..24).unwrap_or_default();
                            let actual = fields
                                .iter()
                                .enumerate()
                                .map(|(index, word)| {
                                    let reference = usize::try_from(u64::from_ne_bytes(
                                        word.to_ne_bytes(),
                                    ))
                                        .ok()
                                        .and_then(NonZeroUsize::new)
                                        .map(TvmRef::<()>::from_encoded);
                                    let resolved = reference
                                        .ok_or(super::super::ManagedMemoryError::UnknownReference)
                                        .and_then(|reference| heap.descriptor(reference))
                                        .map(|descriptor| descriptor.semantic_id().bytes())
                                        .map_err(|error| error.to_string());
                                    (index, resolved)
                                })
                                .collect::<Vec<_>>();
                            format!(
                                "; expected semantic {expected:?}, operand words {fields:?}, actual semantics {actual:?}"
                            )
                        }
                        "TVMC" => {
                            let expected = layout.get(8..24).unwrap_or_default();
                            let actual = fields
                                .iter()
                                .filter_map(|word| {
                                    usize::try_from(u64::from_ne_bytes(word.to_ne_bytes()))
                                        .ok()
                                        .and_then(NonZeroUsize::new)
                                })
                                .filter_map(|word| {
                                    heap.descriptor(TvmRef::<()>::from_encoded(word))
                                        .ok()
                                        .map(|descriptor| descriptor.semantic_id().bytes())
                                })
                                .collect::<Vec<_>>();
                            format!(
                                "; expected collection semantic {expected:?}, operand words {fields:?}, actual reference semantics {actual:?}, admitted collections {:?}",
                                layouts.collection_inventory()
                            )
                        }
                        "TVMP" | "TVMO" => {
                            let expected_bytes = layout
                                .get(8..24)
                                .and_then(|bytes| <[u8; 16]>::try_from(bytes).ok())
                                .unwrap_or_default();
                            let expected = super::super::SemanticTypeId::from_bytes(expected_bytes);
                            let actual = fields.first().map(|word| {
                                let encoded = u64::from_ne_bytes(word.to_ne_bytes());
                                let resolved = usize::try_from(encoded)
                                    .ok()
                                    .and_then(NonZeroUsize::new)
                                    .ok_or(super::super::ManagedMemoryError::UnknownReference)
                                    .and_then(|encoded| {
                                        heap.descriptor(TvmRef::<()>::from_encoded(encoded))
                                    })
                                    .map(|descriptor| {
                                        (
                                            descriptor.semantic_id().bytes(),
                                            descriptor.fingerprint(),
                                        )
                                    });
                                (encoded, resolved)
                            });
                            let admitted = layouts
                                .layouts(expected)
                                .iter()
                                .map(|descriptor| {
                                    (
                                        descriptor.canonical_type(),
                                        descriptor.variant_name(),
                                        descriptor.managed().fingerprint(),
                                    )
                                })
                                .collect::<Vec<_>>();
                            format!(
                                "; expected aggregate semantic {expected_bytes:?}, actual {actual:?}, admitted layouts {admitted:?}"
                            )
                        }
                        _ => String::new(),
                    };
                    format!("{error}; managed operation {family}/{operation}{semantic_context}")
                })
            } else {
                let mut localized_fields = None;
                if let Some(descriptor) = aggregate_descriptor.as_deref() {
                    let mut values = fields.to_vec();
                    for (field, value) in descriptor.fields().iter().zip(&mut values) {
                        let super::super::ManagedFieldType::Reference(semantic) = field.field_type()
                        else {
                            continue;
                        };
                        if !super::super::operation_abi::is_immediate_union_word(*value) {
                            continue;
                        }
                        let variant = super::super::operation_abi::immediate_variant(
                            layouts, semantic, *value,
                        )
                        .map_err(|error| error.to_string())?;
                        let reference = heap
                            .allocate_aggregate_ref(variant, &[])
                            .map_err(|error| error.to_string())?;
                        *value = i64::from_ne_bytes(reference.encoded_abi_word().to_ne_bytes());
                    }
                    localized_fields = Some(values);
                }
                match aggregate_descriptor.as_deref() {
                    Some(descriptor) => heap.allocate_aggregate_descriptor_words(
                        descriptor,
                        localized_fields.as_deref().unwrap_or(fields),
                    ),
                    None => heap.allocate_managed_words_abi(layout, fields),
                }
                    .map_err(|error| {
                        let (heap_owner, heap_token, latest_retired_token) =
                            heap.diagnostic_identity();
                        let reference_tokens = fields
                            .iter()
                            .map(|word| u64::from_ne_bytes(word.to_ne_bytes()) >> 32)
                            .collect::<Vec<_>>();
                        let layout_context = super::super::decode_aggregate_layout(layout)
                            .ok()
                            .map(|descriptor| {
                                let supplied = descriptor
                                    .fields()
                                    .iter()
                                    .zip(fields)
                                    .map(|(field, word)| {
                                        let actual_reference_semantic = match field.field_type() {
                                            super::super::ManagedFieldType::Reference(_) => {
                                                let encoded = u64::from_ne_bytes(word.to_ne_bytes());
                                                usize::try_from(encoded)
                                                    .ok()
                                                    .and_then(NonZeroUsize::new)
                                                    .and_then(|encoded| {
                                                        heap.descriptor(TvmRef::<()>::from_encoded(encoded)).ok()
                                                    })
                                                    .map(|actual| {
                                                        let semantic = actual.semantic_id();
                                                        let canonical = layouts
                                                            .collection(semantic)
                                                            .map(|descriptor| descriptor.canonical_type())
                                                            .or_else(|| {
                                                                layouts
                                                                    .layouts(semantic)
                                                                    .first()
                                                                    .map(|descriptor| descriptor.canonical_type())
                                                            });
                                                        (semantic.bytes(), canonical)
                                                    })
                                            }
                                            _ => None,
                                        };
                                        (
                                            field.name(),
                                            field.field_type(),
                                            actual_reference_semantic,
                                            *word,
                                        )
                                    })
                                    .collect::<Vec<_>>();
                                format!(
                                    "; aggregate {} fields (name, expected, actual-reference-semantic, word) {supplied:?}",
                                    descriptor.canonical_type()
                                )
                            })
                            .unwrap_or_default();
                        format!(
                            "{error}{layout_context}; dispatch owner {}, heap owner {heap_owner}, heap token {heap_token}, latest retired token {latest_retired_token:?}, supplied upper words {reference_tokens:?}",
                            context.owner_id
                        )
                    })
            }
        })?;
        Ok((reference, heap.should_collect()))
    })();
    match allocation {
        Ok((reference, should_collect)) => {
            if should_collect {
                context.collection_requested = 1;
            }
            // SAFETY: Non-null caller-owned result storage remains live for the
            // callback and is written only after complete heap publication.
            unsafe { result.write(reference) };
            0
        }
        Err(error) => {
            let error = if invalid_argument {
                error
            } else {
                format!("error[managed_execution.allocate]: {error}")
            };
            let site = super::super::operation_abi::string_operation_site(layout);
            runtime.last_allocation_error.get_or_insert((error, site));
            MANAGED_ALLOCATION_FAILED_STATUS
        }
    }
}
