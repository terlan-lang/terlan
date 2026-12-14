//! Public sequence allocation tests for the shard-owned managed runtime.

use std::ffi::c_void;
use std::sync::Arc;

use crate::runtime::native_image::{
    TvmBoundaryType, TvmCallableDescriptor, TvmManagedLayoutDescriptor,
};

use super::*;

type TestAllocator =
    unsafe extern "C" fn(*mut c_void, *const u8, u64, *const i64, u64, *mut u64) -> i32;
type TestClosureResolver = unsafe extern "C" fn(
    *mut c_void,
    i64,
    *const i64,
    u64,
    *const i64,
    *const i64,
    u64,
    *mut u64,
    *mut i64,
    u64,
    *mut u64,
) -> i32;
type TestCallableRecorder = unsafe extern "C" fn(*mut c_void, u64);

#[test]
fn callable_coverage_records_each_executed_identity_once() {
    let mut runtime = ManagedExecutionRuntime::runtime_default().expect("managed runtime");
    runtime.start_callable_coverage();
    let recorder = runtime.callable_coverage_callback();
    runtime.with_dispatch(71, |context, _allocator, _resolver| {
        // SAFETY: `callable_coverage_callback` publishes this exact callback ABI.
        let recorder: TestCallableRecorder = unsafe { std::mem::transmute(recorder) };
        // SAFETY: the dispatch context stays live for this synchronous callback.
        unsafe {
            recorder(context, 42);
            recorder(context, 42);
            recorder(context, 7);
        }
    });

    assert_eq!(runtime.finish_callable_coverage(), [7, 42].into());
}

#[test]
fn generated_callback_diagnostics_preserve_the_first_failure() {
    let mut runtime = ManagedExecutionRuntime::runtime_default().expect("managed runtime");
    runtime.retain_allocation_error("first failure".to_string());
    runtime.retain_allocation_error("secondary failure".to_string());

    assert_eq!(
        runtime.take_allocation_error().as_deref(),
        Some("first failure")
    );
}

#[test]
fn generated_allocation_context_requests_collection_at_the_soft_threshold() {
    let descriptor =
        ManagedAggregateDescriptor::tuple("app.PressureCell", vec![ManagedFieldType::Int])
            .expect("pressure-cell descriptor");
    let layout = encode_aggregate_layout(&descriptor).expect("pressure-cell layout");
    let metadata = TvmManagedLayoutDescriptor {
        semantic_id: descriptor.managed().semantic_id().bytes(),
        encoded_layout: layout.clone(),
    };
    let mut runtime =
        ManagedExecutionRuntime::with_image_layouts(&[metadata]).expect("managed runtime");

    let allocations = runtime.with_dispatch(71, |context, allocator, _resolver| {
        // SAFETY: `with_dispatch` supplies this exact call-scoped callback ABI.
        let allocator: TestAllocator = unsafe { std::mem::transmute(allocator) };
        for allocation in 1..=200_000 {
            let mut result = 0_u64;
            // SAFETY: every pointer references live bounded local storage.
            let status = unsafe {
                allocator(
                    context,
                    layout.as_ptr(),
                    layout.len() as u64,
                    [allocation].as_ptr(),
                    1,
                    &mut result,
                )
            };
            assert_eq!(status, 0);
            // SAFETY: the shared ABI offset names an aligned u64 in the live
            // repr(C) dispatch context supplied by `with_dispatch`.
            let requested = unsafe {
                context
                    .cast::<u8>()
                    .add(MANAGED_CONTEXT_COLLECTION_REQUESTED_OFFSET as usize)
                    .cast::<u64>()
                    .read()
            };
            if requested != 0 {
                return allocation;
            }
        }
        0
    });

    assert_ne!(allocations, 0, "allocator never published heap pressure");
    assert!(allocations < 200_000);
}

#[test]
fn generated_fallback_aggregate_layout_is_decoded_once() {
    let descriptor =
        ManagedAggregateDescriptor::tuple("app.FallbackCell", vec![ManagedFieldType::Int])
            .expect("fallback descriptor");
    let layout = encode_aggregate_layout(&descriptor).expect("fallback layout");
    let mut runtime = ManagedExecutionRuntime::runtime_default().expect("managed runtime");

    runtime.with_dispatch(71, |context, allocator, _resolver| {
        // SAFETY: `with_dispatch` supplies this exact call-scoped callback ABI.
        let allocator: TestAllocator = unsafe { std::mem::transmute(allocator) };
        for value in [7, 11] {
            let mut result = 0_u64;
            // SAFETY: every pointer references live bounded local storage.
            let status = unsafe {
                allocator(
                    context,
                    layout.as_ptr(),
                    layout.len() as u64,
                    [value].as_ptr(),
                    1,
                    &mut result,
                )
            };
            assert_eq!(status, 0);
        }
    });

    assert_eq!(runtime.fallback_aggregate_layout_count(), 1);
    assert_eq!(
        runtime
            .cached_fallback_aggregate_layout(&layout)
            .expect("cached fallback"),
        &descriptor,
    );
}

#[test]
fn generated_projection_callback_reads_without_allocating() {
    let inner =
        ManagedAggregateDescriptor::tuple("app.ProjectionInner", vec![ManagedFieldType::Int])
            .expect("inner descriptor");
    let outer = ManagedAggregateDescriptor::record(
        "app.ProjectionOuter",
        vec![
            (
                "inner".to_string(),
                ManagedFieldType::Reference(inner.managed().semantic_id()),
            ),
            ("count".to_string(), ManagedFieldType::Int),
        ],
    )
    .expect("outer descriptor");
    let inner_layout = encode_aggregate_layout(&inner).expect("inner layout");
    let outer_layout = encode_aggregate_layout(&outer).expect("outer layout");
    let layouts = [&inner, &outer]
        .into_iter()
        .map(|descriptor| TvmManagedLayoutDescriptor {
            semantic_id: descriptor.managed().semantic_id().bytes(),
            encoded_layout: encode_aggregate_layout(descriptor).expect("layout"),
        })
        .collect::<Vec<_>>();
    let mut runtime =
        ManagedExecutionRuntime::with_image_layouts(&layouts).expect("managed runtime");

    let projected = runtime.with_dispatch(73, |context, allocator, _resolver| {
        // SAFETY: `with_dispatch` supplies this exact call-scoped callback ABI.
        let allocator: TestAllocator = unsafe { std::mem::transmute(allocator) };
        let allocate = |layout: &[u8], fields: &[i64]| {
            let mut result = 0_u64;
            // SAFETY: every pointer references live bounded local storage.
            let status = unsafe {
                allocator(
                    context,
                    layout.as_ptr(),
                    layout.len() as u64,
                    fields.as_ptr(),
                    fields.len() as u64,
                    &mut result,
                )
            };
            assert_eq!(status, 0);
            result
        };
        let inner_reference = allocate(&inner_layout, &[7]);
        let outer_reference = allocate(
            &outer_layout,
            &[i64::from_ne_bytes(inner_reference.to_ne_bytes()), 11],
        );
        let reference_projection =
            encode_aggregate_field_operation(outer.managed().semantic_id(), 0)
                .expect("reference projection");
        let scalar_projection =
            encode_aggregate_scalar_field_operation(outer.managed().semantic_id(), 1)
                .expect("scalar projection");
        let projected_reference = allocate(
            &reference_projection,
            &[i64::from_ne_bytes(outer_reference.to_ne_bytes())],
        );
        let projected_scalar = allocate(
            &scalar_projection,
            &[i64::from_ne_bytes(outer_reference.to_ne_bytes())],
        );
        (inner_reference, projected_reference, projected_scalar)
    });

    assert_eq!(projected.0, projected.1);
    assert_eq!(projected.2, 11);
    assert_eq!(runtime.heap_usage(73), Some((24, 2)));
}

/// Pins authenticated callable membership into every empty shard fork.
#[test]
fn executable_metadata_installs_generation_scoped_closure_dispatch() {
    let callable = TvmCallableDescriptor {
        id: 71,
        parameters: vec![TvmBoundaryType::Int],
        results: vec![TvmBoundaryType::Int],
        captures: Vec::new(),
    };
    let runtime = ManagedExecutionRuntime::with_executable_image_metadata(
        &[],
        &[],
        &[],
        [9; 32],
        &[callable],
    )
    .expect("executable managed metadata");
    let dispatch = runtime.closure_dispatch().expect("closure dispatch");
    assert_eq!(dispatch.generation().digest(), [9; 32]);
    assert_eq!(
        dispatch
            .closure_descriptor(71)
            .expect("callable descriptor")
            .callable_id(),
        71
    );

    let fork = runtime.fork_empty();
    assert_eq!(
        fork.closure_dispatch()
            .expect("fork closure dispatch")
            .generation()
            .digest(),
        [9; 32]
    );
    assert!(ManagedExecutionRuntime::runtime_default()
        .expect("metadata-only runtime")
        .closure_dispatch()
        .expect_err("no executable generation")
        .contains("no admitted executable generation"));
}

/// Exercises the exact generated-code seam for validating and unpacking a closure.
#[test]
fn dispatch_context_resolves_owned_closure_without_code_pointers() {
    let callable = TvmCallableDescriptor {
        id: 73,
        parameters: vec![TvmBoundaryType::Int],
        results: vec![TvmBoundaryType::Int],
        captures: vec![TvmBoundaryType::Int],
    };
    let mut runtime = ManagedExecutionRuntime::with_executable_image_metadata(
        &[],
        &[],
        &[],
        [11; 32],
        &[callable],
    )
    .expect("executable managed metadata");
    let layout = encode_closure_allocation(73).expect("closure allocation ABI");
    let type_words = TvmBoundaryType::Int.transition_words();
    let resolved = runtime.with_dispatch(72, |context, allocator, resolver| {
        // SAFETY: `with_dispatch` supplies these exact call-scoped callback ABIs.
        let allocator: TestAllocator = unsafe { std::mem::transmute(allocator) };
        // SAFETY: same fixed callback contract as above.
        let resolver: TestClosureResolver = unsafe { std::mem::transmute(resolver) };
        let mut closure = 0_u64;
        // SAFETY: every pointer references live bounded local storage.
        let status = unsafe {
            allocator(
                context,
                layout.as_ptr(),
                layout.len() as u64,
                [40_i64].as_ptr(),
                1,
                &mut closure,
            )
        };
        assert_eq!(status, 0);
        let mut target = 0_u64;
        let mut words = [0_i64; 2];
        let mut word_count = 0_u64;
        // SAFETY: closure and all type/value/output buffers remain live for the call.
        let status = unsafe {
            resolver(
                context,
                i64::from_ne_bytes(closure.to_ne_bytes()),
                type_words.as_ptr(),
                1,
                [2_i64].as_ptr(),
                type_words.as_ptr(),
                1,
                &mut target,
                words.as_mut_ptr(),
                words.len() as u64,
                &mut word_count,
            )
        };
        (status, target, words, word_count)
    });

    assert_eq!(resolved, (0, 73, [40, 2], 2));
    assert!(runtime.take_allocation_error().is_none());
}

/// Rolls back the backing Bytes allocation when a Binary range is invalid.
#[test]
fn binary_argument_allocation_is_atomic_on_invalid_bit_length() {
    let mut runtime = ManagedExecutionRuntime::runtime_default().expect("managed runtime");
    let error = runtime
        .allocate_binary_value(81, &[0], 9)
        .expect_err("out-of-range Binary");
    assert!(error.contains("binary slice exceeds its backing bytes"));
    assert_eq!(runtime.heap_usage(81), Some((0, 0)));
}

/// Rejects zero actor identities before publishing public managed data.
#[test]
fn public_sequence_allocation_rejects_zero_owner() {
    let mut runtime = ManagedExecutionRuntime::runtime_default().expect("managed runtime");
    let error = runtime
        .allocate_string_value(0, "not-owned")
        .expect_err("zero owner");
    assert!(error.contains("actor identity must be nonzero"));
    assert_eq!(runtime.actor_count(), 0);
}

#[test]
fn completed_actor_heap_capacity_is_reused_with_a_fresh_owner_token() {
    let mut runtime = ManagedExecutionRuntime::runtime_default().expect("managed runtime");
    let stale = runtime
        .allocate_string_value(81, "first owner")
        .expect("first actor string");

    runtime.release_owner(81);
    assert_eq!(runtime.actor_count(), 0);
    assert_eq!(runtime.recycled_heap_count(), 1);

    let current = runtime
        .allocate_string_value(82, "second owner")
        .expect("second actor string");
    assert_eq!(runtime.recycled_heap_count(), 0);
    assert_eq!(
        runtime
            .materialize_string_value(82, current)
            .expect("current owner reference"),
        "second owner"
    );
    let error = runtime
        .materialize_string_value(82, stale)
        .expect_err("recycled heap must reject prior-owner reference");
    assert!(error.contains("reference"), "{error}");
}

#[test]
fn fixed_owner_heap_resets_in_place_with_stale_token_protection() {
    let mut runtime = ManagedExecutionRuntime::runtime_default().expect("managed runtime");
    let stale = runtime
        .allocate_string_value(81, "first request")
        .expect("first request string");

    runtime.reset_owner(81);
    assert_eq!(runtime.actor_count(), 1);
    assert_eq!(runtime.recycled_heap_count(), 0);

    let current = runtime
        .allocate_string_value(81, "second request")
        .expect("second request string");
    assert_eq!(
        runtime
            .materialize_string_value(81, current)
            .expect("current request reference"),
        "second request"
    );
    let error = runtime
        .materialize_string_value(81, stale)
        .expect_err("reset heap must reject prior-request reference");
    assert!(error.contains("reference"), "{error}");
}

/// Copies a native aggregate directly between actor heaps and rolls it back atomically.
#[test]
fn managed_mailbox_copy_preserves_type_owner_and_rollback_boundary() {
    let mut runtime = ManagedExecutionRuntime::runtime_default().expect("managed runtime");
    let descriptor = Arc::new(
        ManagedAggregateDescriptor::tuple(
            "app.Pair",
            vec![ManagedFieldType::Int, ManagedFieldType::Bool],
        )
        .expect("Pair descriptor"),
    );
    let semantic = descriptor.managed().semantic_id();
    let source = runtime
        .with_public_allocation(83, |heap, _| {
            heap.allocate_aggregate(
                descriptor,
                &[ManagedFieldValue::Int(41), ManagedFieldValue::Bool(true)],
            )
            .map_err(|error| error.to_string())
        })
        .expect("source Pair");
    let source_word = i64::from_ne_bytes(source.encoded_abi_word().to_ne_bytes());
    let boundary = TvmBoundaryType::Managed(semantic.bytes());

    let fragment = runtime
        .copy_mailbox_value(83, 84, &boundary, source_word)
        .expect("copy Pair into receiver heap");

    assert_eq!(fragment.sender().get(), 83);
    assert_eq!(fragment.receiver().get(), 84);
    assert_eq!(fragment.copied_objects(), 1);
    assert_ne!(fragment.root_reference(), source.erase());
    runtime
        .validate_boundary_reference(
            84,
            &boundary,
            i64::from_ne_bytes(fragment.root_reference().encoded_abi_word().to_ne_bytes()),
        )
        .expect("receiver owns copied root");
    assert!(runtime
        .validate_boundary_reference(84, &boundary, source_word)
        .is_err());

    runtime
        .rollback_mailbox_value(fragment.fragment_id())
        .expect("rollback unpublished receiver graph");
    assert_eq!(runtime.heap_usage(84), Some((0, 0)));
    assert_eq!(runtime.heap_usage(83).map(|usage| usage.1), Some(1));
}

/// Retains immutable self-send graphs without allocating a duplicate object.
#[test]
fn managed_mailbox_self_send_adds_only_a_precise_root() {
    let mut runtime = ManagedExecutionRuntime::runtime_default().expect("managed runtime");
    let descriptor = Arc::new(
        ManagedAggregateDescriptor::tuple("app.Single", vec![ManagedFieldType::Int])
            .expect("Single descriptor"),
    );
    let semantic = descriptor.managed().semantic_id();
    let source = runtime
        .with_public_allocation(85, |heap, _| {
            heap.allocate_aggregate(descriptor, &[ManagedFieldValue::Int(47)])
                .map_err(|error| error.to_string())
        })
        .expect("source Single");
    let before = runtime.heap_usage(85);

    let fragment = runtime
        .copy_mailbox_value(
            85,
            85,
            &TvmBoundaryType::Managed(semantic.bytes()),
            i64::from_ne_bytes(source.encoded_abi_word().to_ne_bytes()),
        )
        .expect("retain self-send root");

    assert_eq!(fragment.root_reference(), source.erase());
    assert_eq!(fragment.receiver_heap_bytes(), 0);
    assert_eq!(runtime.heap_usage(85), before);
}

/// Payload-free union alternatives are compact values, not actor-heap roots.
#[test]
fn continuation_capture_transports_nullary_union_without_an_owner_heap() {
    let none = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Evidence]",
        "None",
        0,
        2,
        Vec::new(),
    )
    .expect("None descriptor");
    let some = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Evidence]",
        "Some",
        1,
        2,
        vec![(None, ManagedFieldType::Int)],
    )
    .expect("Some descriptor");
    let semantic = none.managed().semantic_id();
    let layouts = [&none, &some]
        .into_iter()
        .map(|descriptor| TvmManagedLayoutDescriptor {
            semantic_id: semantic.bytes(),
            encoded_layout: encode_aggregate_layout(descriptor).expect("encode Option layout"),
        })
        .collect::<Vec<_>>();
    let runtime = ManagedExecutionRuntime::with_executable_image_metadata(
        &layouts,
        &[],
        &["none".to_string(), "some".to_string()],
        [17; 32],
        &[],
    )
    .expect("managed runtime");
    let none_word = runtime.encode_atom_value("none").expect("None atom");
    let types = [
        TvmBoundaryType::Managed(semantic.bytes()),
        TvmBoundaryType::Int,
    ];
    let values = [none_word, 41];

    runtime
        .validate_boundary_value(91, &types[0], none_word)
        .expect("validate compact None result");

    let (transported, pending) = runtime
        .park_continuation_captures(91, 93, &types, &values)
        .expect("park compact None");
    assert_eq!(transported, values);
    assert!(pending.is_none());
    assert_eq!(
        runtime
            .restore_continuation_captures(91, 93, &types, &transported, pending)
            .expect("restore compact None"),
        values
    );
    assert_eq!(runtime.heap_usage(91), None);
}

/// Continuation transport canonicalizes generated nullary allocations.
#[test]
fn generated_nullary_union_capture_is_actor_independent() {
    let none = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Authorization]",
        "None",
        0,
        2,
        Vec::new(),
    )
    .expect("None descriptor");
    let some = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Authorization]",
        "Some",
        1,
        2,
        vec![(None, ManagedFieldType::Int)],
    )
    .expect("Some descriptor");
    let semantic = none.managed().semantic_id();
    let none_layout = encode_aggregate_layout(&none).expect("encode None layout");
    let layouts = [&none, &some]
        .into_iter()
        .map(|descriptor| TvmManagedLayoutDescriptor {
            semantic_id: semantic.bytes(),
            encoded_layout: encode_aggregate_layout(descriptor).expect("encode Option layout"),
        })
        .collect::<Vec<_>>();
    let mut runtime = ManagedExecutionRuntime::with_executable_image_metadata(
        &layouts,
        &[],
        &["none".to_string(), "some".to_string()],
        [18; 32],
        &[],
    )
    .expect("managed runtime");

    let allocated = runtime.with_dispatch(95, |context, allocator, _resolver| {
        // SAFETY: `with_dispatch` supplies this exact call-scoped callback ABI.
        let allocator: TestAllocator = unsafe { std::mem::transmute(allocator) };
        let mut result = u64::MAX;
        // SAFETY: every pointer references live bounded local storage.
        let status = unsafe {
            allocator(
                context,
                none_layout.as_ptr(),
                none_layout.len() as u64,
                std::ptr::null(),
                0,
                &mut result,
            )
        };
        (status, result)
    });
    let expected = runtime.encode_atom_value("none").expect("None atom") as u64;
    assert_eq!(allocated.0, 0);
    assert_ne!(allocated.1, expected);

    let boundary = [TvmBoundaryType::Managed(semantic.bytes())];
    let values = [i64::from_ne_bytes(allocated.1.to_ne_bytes())];
    let (transported, pending) = runtime
        .park_continuation_captures(99, 103, &boundary, &values)
        .expect("park None under a different actor");
    assert_eq!(transported, [i64::from_ne_bytes(expected.to_ne_bytes())]);
    assert!(pending.is_none());
    assert_eq!(runtime.heap_usage(95).map(|(_, objects)| objects), Some(1));
    assert_eq!(runtime.heap_usage(99), None);
}

/// Contextual union capture accepts its admitted payload-free constructor identity.
#[test]
fn generated_nullary_constructor_identity_compacts_for_expected_union() {
    let expected_none = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Authorization]",
        "None",
        0,
        2,
        Vec::new(),
    )
    .expect("expected None descriptor");
    let expected_some = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Authorization]",
        "Some",
        1,
        2,
        vec![(None, ManagedFieldType::Int)],
    )
    .expect("expected Some descriptor");
    let constructor_none =
        ManagedAggregateDescriptor::constructor("std.core.Option.None", "None", 0, 1, Vec::new())
            .expect("constructor None descriptor");
    let expected_semantic = expected_none.managed().semantic_id();
    let constructor_semantic = constructor_none.managed().semantic_id();
    assert_ne!(expected_semantic, constructor_semantic);
    let constructor_layout =
        encode_aggregate_layout(&constructor_none).expect("encode constructor None layout");
    let layouts = [&expected_none, &expected_some, &constructor_none]
        .into_iter()
        .map(|descriptor| TvmManagedLayoutDescriptor {
            semantic_id: descriptor.managed().semantic_id().bytes(),
            encoded_layout: encode_aggregate_layout(descriptor).expect("encode managed layout"),
        })
        .collect::<Vec<_>>();
    let mut runtime = ManagedExecutionRuntime::with_executable_image_metadata(
        &layouts,
        &[],
        &["none".to_string(), "some".to_string()],
        [24; 32],
        &[],
    )
    .expect("managed runtime");

    let allocated = runtime.with_dispatch(121, |context, allocator, _resolver| {
        // SAFETY: `with_dispatch` supplies this exact call-scoped callback ABI.
        let allocator: TestAllocator = unsafe { std::mem::transmute(allocator) };
        let mut result = u64::MAX;
        // SAFETY: every pointer references live bounded local storage.
        let status = unsafe {
            allocator(
                context,
                constructor_layout.as_ptr(),
                constructor_layout.len() as u64,
                std::ptr::null(),
                0,
                &mut result,
            )
        };
        (status, result)
    });
    assert_eq!(allocated.0, 0);

    let boundary = [TvmBoundaryType::Managed(expected_semantic.bytes())];
    let values = [i64::from_ne_bytes(allocated.1.to_ne_bytes())];
    let (transported, pending) = runtime
        .park_continuation_captures(123, 125, &boundary, &values)
        .expect("park constructor None for contextual Option");
    assert_eq!(
        transported,
        [runtime.encode_atom_value("none").expect("None atom")]
    );
    assert!(pending.is_none());
    assert_eq!(runtime.heap_usage(121).map(|(_, objects)| objects), Some(1));
    assert_eq!(runtime.heap_usage(123), None);
}

/// Managed records localize compact union fields into their owning actor heap.
#[test]
fn generated_record_boxes_nullary_union_field_for_its_owner() {
    let none = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Authorization]",
        "None",
        0,
        2,
        Vec::new(),
    )
    .expect("None descriptor");
    let some = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Authorization]",
        "Some",
        1,
        2,
        vec![(None, ManagedFieldType::Int)],
    )
    .expect("Some descriptor");
    let semantic = none.managed().semantic_id();
    let holder = ManagedAggregateDescriptor::record(
        "app.AuthorizationHolder",
        vec![(
            "authorization".to_string(),
            ManagedFieldType::Reference(semantic),
        )],
    )
    .expect("holder descriptor");
    let holder_layout = encode_aggregate_layout(&holder).expect("encode holder layout");
    let layouts = [&none, &some, &holder]
        .into_iter()
        .map(|descriptor| TvmManagedLayoutDescriptor {
            semantic_id: descriptor.managed().semantic_id().bytes(),
            encoded_layout: encode_aggregate_layout(descriptor).expect("encode managed layout"),
        })
        .collect::<Vec<_>>();
    let mut runtime = ManagedExecutionRuntime::with_executable_image_metadata(
        &layouts,
        &[],
        &["none".to_string(), "some".to_string()],
        [20; 32],
        &[],
    )
    .expect("managed runtime");
    let none_word = runtime.encode_atom_value("none").expect("None atom");

    let allocated = runtime.with_dispatch(105, |context, allocator, _resolver| {
        // SAFETY: `with_dispatch` supplies this exact call-scoped callback ABI.
        let allocator: TestAllocator = unsafe { std::mem::transmute(allocator) };
        let mut result = 0;
        // SAFETY: every pointer references live bounded local storage.
        let status = unsafe {
            allocator(
                context,
                holder_layout.as_ptr(),
                holder_layout.len() as u64,
                [none_word].as_ptr(),
                1,
                &mut result,
            )
        };
        (status, result)
    });
    assert_eq!(allocated.0, 0);
    assert_ne!(allocated.1, none_word as u64);
    assert!(runtime.take_allocation_error().is_none());
    assert!(runtime
        .heap_usage(105)
        .is_some_and(|(_, objects)| objects == 2));
}

/// Compact and heap-backed alternatives retain their original capture order.
#[test]
fn continuation_capture_mixes_nullary_union_and_owned_reference() {
    let none = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Evidence]",
        "None",
        0,
        2,
        Vec::new(),
    )
    .expect("None descriptor");
    let some = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Evidence]",
        "Some",
        1,
        2,
        vec![(None, ManagedFieldType::Int)],
    )
    .expect("Some descriptor");
    let semantic = none.managed().semantic_id();
    let mut layouts = [&none, &some]
        .into_iter()
        .map(|descriptor| TvmManagedLayoutDescriptor {
            semantic_id: semantic.bytes(),
            encoded_layout: encode_aggregate_layout(descriptor).expect("encode Option layout"),
        })
        .collect::<Vec<_>>();
    let unrelated = ManagedAggregateDescriptor::constructor(
        "app.Option[app.Other]",
        "Some",
        1,
        2,
        vec![(None, ManagedFieldType::Int)],
    )
    .expect("different nominal payload with identical storage");
    let other = unrelated.managed().semantic_id().bytes();
    layouts.push(TvmManagedLayoutDescriptor {
        semantic_id: other,
        encoded_layout: encode_aggregate_layout(&unrelated).expect("encode unrelated layout"),
    });
    let mut runtime = ManagedExecutionRuntime::with_executable_image_metadata(
        &layouts,
        &[],
        &["none".to_string(), "some".to_string()],
        [19; 32],
        &[],
    )
    .expect("managed runtime");
    let none_word = runtime.encode_atom_value("none").expect("None atom");
    let some_reference = runtime
        .with_public_allocation(97, |heap, _layouts| {
            heap.allocate_aggregate(Arc::new(some.clone()), &[ManagedFieldValue::Int(43)])
                .map_err(|error| error.to_string())
        })
        .expect("Some value");
    let some_word = i64::from_ne_bytes(some_reference.encoded_abi_word().to_ne_bytes());
    let boundary = TvmBoundaryType::Managed(semantic.bytes());
    let types = [boundary.clone(), boundary, TvmBoundaryType::Bool];
    let values = [none_word, some_word, 1];

    // An owned payload must retain its precise semantic identity even
    // when the preceding nullary alternative is transported as an atom.
    let mut wrong = types.clone();
    wrong[1] = TvmBoundaryType::Managed(other);
    let error = runtime
        .park_continuation_captures(97, 101, &wrong, &values)
        .err()
        .expect("reject a capture of the wrong semantic type");
    assert!(error.contains("error[tvm.managed.type]"), "{error}");

    let (transported, pending) = runtime
        .park_continuation_captures(97, 101, &types, &values)
        .expect("park mixed Option alternatives");
    assert_eq!(transported, [none_word, 1]);
    assert!(pending.is_some());
    assert_eq!(
        runtime
            .restore_continuation_captures(97, 101, &types, &transported, pending)
            .expect("restore mixed Option alternatives"),
        values
    );
}
