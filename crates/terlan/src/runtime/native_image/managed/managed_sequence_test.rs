use super::*;
use crate::runtime::native_image::managed::{ActorId, HeapLimits, ManagedRoot, RootLocation};

fn heap() -> ActorHeap {
    ActorHeap::new(
        ActorId::new(71).expect("actor"),
        HeapLimits::new(128, 1024 * 1024).expect("limits"),
    )
    .expect("heap")
}

#[test]
fn external_string_limit_includes_its_header_and_existing_storage() {
    let mut heap =
        ActorHeap::new(ActorId::new(72).unwrap(), HeapLimits::new(8, 16).unwrap()).unwrap();
    assert_eq!(
        heap.allocate_shared_string(Bytes::from_static(b"123456789")),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
    assert_eq!((heap.allocated_bytes(), heap.object_count()), (0, 0));
    let value = heap
        .allocate_shared_string(Bytes::from_static(b"12345678"))
        .unwrap();
    assert_eq!(heap.read_string(value), Ok("12345678"));
    let before = (heap.allocated_bytes(), heap.object_count());
    assert_eq!(
        heap.allocate_shared_string(Bytes::new()),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
    assert_eq!((heap.allocated_bytes(), heap.object_count()), before);
}

#[test]
fn external_string_limit_includes_destination_alignment() {
    let mut heap =
        ActorHeap::new(ActorId::new(73).unwrap(), HeapLimits::new(8, 16).unwrap()).unwrap();
    let descriptor = std::sync::Arc::new(
        ManagedTypeDescriptor::new(
            SemanticTypeId::from_canonical("quota.Padding").unwrap(),
            1,
            1,
            Vec::new(),
            AllocationClass::Young,
        )
        .unwrap(),
    );
    heap.allocate::<()>(descriptor, &[1], &[]).unwrap();
    assert_eq!(
        heap.allocate_shared_string(Bytes::from_static(b"x")),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
    assert_eq!((heap.allocated_bytes(), heap.object_count()), (1, 1));
}

#[test]
fn strings_and_bytes_preserve_empty_unicode_and_nul_payloads() {
    let mut heap = heap();
    let empty = heap.allocate_string("").expect("empty string");
    let unicode = heap.allocate_string("Terlan λ").expect("unicode string");
    let bytes = heap.allocate_bytes(&[0, 1, 255]).expect("bytes");

    assert_eq!(heap.read_string(empty), Ok(""));
    assert_eq!(heap.read_string(unicode), Ok("Terlan λ"));
    assert_eq!(heap.read_bytes(bytes), Ok(&[0, 1, 255][..]));
    assert_eq!(
        heap.allocate_string_bytes(&[0xff, 0xfe]),
        Err(ManagedMemoryError::InvalidUtf8)
    );
}

#[test]
fn equal_sequence_shapes_reuse_immutable_descriptors_without_crossing_types() {
    let mut heap = heap();
    let first = heap.allocate_string("first").expect("first string");
    let first_descriptor = heap.descriptor(first).expect("first descriptor") as *const _;
    let second = heap.allocate_string("other").expect("equal-size string");
    let bytes = heap.allocate_bytes(b"bytes").expect("equal-size bytes");

    assert_eq!(
        first_descriptor,
        heap.descriptor(second).expect("second descriptor") as *const _
    );
    assert_ne!(
        first_descriptor,
        heap.descriptor(bytes).expect("bytes descriptor") as *const _
    );
}

#[test]
fn binary_slices_enforce_bounds_and_bit_order() {
    let mut heap = heap();
    let storage = heap
        .allocate_bytes(&[0b1011_0001, 0b0100_0000])
        .expect("storage");
    let aligned = heap.allocate_binary(storage, 0, 8).expect("aligned");
    let unaligned = heap.allocate_binary(storage, 3, 7).expect("unaligned");

    let aligned = heap.read_binary(aligned).expect("aligned view");
    assert!(aligned.is_byte_aligned());
    assert_eq!(aligned.aligned_bytes(), Some(&[0b1011_0001][..]));
    assert_eq!(aligned.storage(), &[0b1011_0001, 0b0100_0000]);

    let unaligned = heap.read_binary(unaligned).expect("unaligned view");
    assert!(!unaligned.is_byte_aligned());
    assert_eq!(unaligned.aligned_bytes(), None);
    assert_eq!(unaligned.bit_offset(), 3);
    assert_eq!(unaligned.bit_length(), 7);
    assert_eq!(
        (0..7).map(|index| unaligned.bit(index)).collect::<Vec<_>>(),
        vec![
            Some(true),
            Some(false),
            Some(false),
            Some(false),
            Some(true),
            Some(false),
            Some(true)
        ]
    );
    assert_eq!(unaligned.bit(7), None);
    assert_eq!(
        heap.allocate_binary(storage, 15, 2),
        Err(ManagedMemoryError::InvalidBitRange)
    );
    assert_eq!(
        heap.allocate_binary(storage, usize::MAX, 1),
        Err(ManagedMemoryError::InvalidBitRange)
    );
}

#[test]
fn sequence_graph_survives_precise_relocation() {
    let mut heap = heap();
    let storage = heap.allocate_bytes(b"abcdef").expect("storage");
    let binary = heap.allocate_binary(storage, 8, 24).expect("binary");
    let old_storage = storage;
    let old_binary = binary;
    let mut roots = [ManagedRoot::new(
        heap.owner(),
        RootLocation::Mailbox {
            fragment: 1,
            slot: 0,
        },
        binary.erase(),
    )];

    let stats = heap.collect(&mut roots, 4096).expect("collect");
    let relocated: TvmRef<ManagedBinary> = roots[0].reference().cast();
    let view = heap.read_binary(relocated).expect("relocated binary");

    assert_eq!(view.aligned_bytes(), Some(&b"bcd"[..]));
    assert_eq!(stats.objects_after, 2);
    assert_eq!(
        heap.read(old_binary),
        Err(ManagedMemoryError::StaleReference)
    );
    assert_eq!(
        heap.read(old_storage),
        Err(ManagedMemoryError::StaleReference)
    );
}

#[test]
fn typed_sequence_access_rejects_wrong_and_foreign_references() {
    let mut first = heap();
    let second = ActorHeap::new(
        ActorId::new(72).expect("actor"),
        HeapLimits::new(128, 4096).expect("limits"),
    )
    .expect("heap");
    let bytes = first.allocate_bytes(b"typed").expect("bytes");
    let forged_string: TvmRef<ManagedString> = bytes.erase().cast();

    assert_eq!(
        first.read_string(forged_string),
        Err(ManagedMemoryError::ManagedTypeMismatch)
    );
    assert_eq!(
        second.read_bytes(bytes),
        Err(ManagedMemoryError::CrossActorReference)
    );
}

#[test]
fn reused_heap_releases_large_capacity_after_sustained_small_requests() {
    let mut heap = ActorHeap::new(
        ActorId::new(73).expect("actor"),
        HeapLimits::new(1024 * 1024, 4 * 1024 * 1024).expect("limits"),
    )
    .expect("heap");
    heap.allocate_bytes(&vec![1; 1024 * 1024])
        .expect("large request");
    let large_capacity = heap.retained_capacity_bytes();
    heap.reclaim_for_reuse();

    for _ in 0..8 {
        heap.allocate_string("small").expect("small request");
        heap.reclaim_for_reuse();
    }

    assert!(large_capacity > 256 * 1024);
    assert!(heap.retained_capacity_bytes() < large_capacity / 2);
}

#[test]
fn collection_reports_the_full_external_string_budget_once() {
    let mut heap = heap();
    let dead = heap
        .allocate_shared_string(Bytes::from_static(b"dead"))
        .unwrap();
    let text = "live λ";
    let value = heap
        .allocate_shared_string(Bytes::from_static(text.as_bytes()))
        .unwrap();
    let mut roots = [0, 1].map(|slot| {
        ManagedRoot::new(
            heap.owner(),
            RootLocation::ActorState { slot },
            value.erase(),
        )
    });
    let budget = MANAGED_SEQUENCE_HEADER_BYTES + text.len() + 32;
    assert_eq!(
        heap.collect(&mut roots, budget - 1),
        Err(ManagedMemoryError::CollectionBudgetExceeded)
    );
    assert_eq!(heap.collection_count(), 0);
    assert_eq!(heap.read_string(dead), Ok("dead"));
    assert!(roots.iter().all(|root| root.reference() == value.erase()));

    let stats = heap.collect(&mut roots, budget).unwrap();
    assert_eq!(stats.work_bytes, budget);
    assert_eq!(stats.objects_after, 1);
    assert_eq!(stats.bytes_after, MANAGED_SEQUENCE_HEADER_BYTES);
    assert_eq!(roots[0].reference(), roots[1].reference());
    assert_eq!(heap.read_string(roots[0].reference().cast()), Ok(text));
    assert_eq!(
        heap.read_string(value),
        Err(ManagedMemoryError::StaleReference)
    );
}

#[test]
fn external_storage_counts_toward_inline_limits_and_collection_pressure() {
    let mut heap =
        ActorHeap::new(ActorId::new(74).unwrap(), HeapLimits::new(24, 32).unwrap()).unwrap();
    heap.allocate_shared_string(Bytes::from_static(b"12345678"))
        .unwrap();
    assert!(!heap.should_collect());
    let live = heap
        .allocate_shared_string(Bytes::from_static(b"abcdefgh"))
        .unwrap();
    assert!(heap.should_collect());
    assert_eq!(
        heap.allocate_bytes(b""),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );

    let mut roots = [ManagedRoot::new(
        heap.owner(),
        RootLocation::ActorState { slot: 0 },
        live.erase(),
    )];
    heap.collect(&mut roots, 1024).unwrap();
    assert!(!heap.should_collect());
    assert_eq!(
        heap.read_string(roots[0].reference().cast()),
        Ok("abcdefgh")
    );
    heap.allocate_bytes(b"12345678").unwrap();
    assert_eq!(
        heap.allocate_string(""),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
}

#[test]
fn receiver_reserves_external_storage_and_refunds_rolled_back_graphs() {
    let mut source = heap();
    let value = source
        .allocate_shared_string(Bytes::from_static(b"abcdefgh"))
        .unwrap();
    let copy = |receiver: &mut ActorHeap| {
        source.copy_message_graph_to(
            value.erase(),
            managed_string_semantic_id(),
            receiver,
            1,
            1024,
        )
    };
    let receiver = |limit| {
        ActorHeap::new(
            ActorId::new(75).unwrap(),
            HeapLimits::new(8, limit).unwrap(),
        )
        .unwrap()
    };
    let mut short = receiver(31);
    let prior = short
        .allocate_shared_string(Bytes::from_static(b"12345678"))
        .unwrap();
    assert_eq!(
        copy(&mut short),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
    assert_eq!(short.object_count(), 1);
    assert_eq!(short.read_string(prior), Ok("12345678"));

    let mut exact = receiver(32);
    exact
        .allocate_shared_string(Bytes::from_static(b"12345678"))
        .unwrap();
    let fragment = copy(&mut exact).unwrap();
    assert_eq!(
        exact.read_string(fragment.root_reference().cast()),
        Ok("abcdefgh")
    );
    assert_eq!(
        exact.allocate_bytes(b""),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
    exact.rollback_message_graph(&fragment).unwrap();
    assert_eq!(exact.object_count(), 1);
    copy(&mut exact).unwrap();
}

#[test]
fn failed_allocation_and_heap_reuse_release_external_charges() {
    let mut heap =
        ActorHeap::new(ActorId::new(76).unwrap(), HeapLimits::new(8, 16).unwrap()).unwrap();
    let fill = |heap: &mut ActorHeap| heap.allocate_shared_string(Bytes::from_static(b"12345678"));
    let result = heap.with_allocation_transaction(|heap| {
        fill(heap)?;
        heap.allocate_bytes(b"oversize")
    });
    assert_eq!(result, Err(ManagedMemoryError::AllocationLimitExceeded));
    assert_eq!(heap.object_count(), 0);
    fill(&mut heap).unwrap();
    heap.reclaim_all();
    fill(&mut heap).unwrap();
    heap.reclaim_for_reuse();
    fill(&mut heap).unwrap();
}

#[test]
fn mixed_payload_limit_applies_to_aggregates_and_borrowed_ranges() {
    let mut heap =
        ActorHeap::new(ActorId::new(77).unwrap(), HeapLimits::new(8, 40).unwrap()).unwrap();
    let external = heap
        .allocate_shared_string(Bytes::from_static(b"abcdefgh"))
        .unwrap();
    let inline = heap.allocate_string("abcd").unwrap();
    let before = (heap.allocated_bytes(), heap.object_count());
    let descriptor = Arc::new(
        ManagedTypeDescriptor::new(
            SemanticTypeId::from_canonical("quota.Pair").unwrap(),
            16,
            8,
            Vec::new(),
            AllocationClass::Young,
        )
        .unwrap(),
    );
    assert_eq!(
        heap.allocate::<()>(descriptor, &[0; 16], &[]),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
    assert_eq!(
        heap.concatenate_strings(inline, inline),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
    assert_eq!(
        heap.prepend_string_literal("efgh", inline),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
    assert_eq!((heap.allocated_bytes(), heap.object_count()), before);
    assert_eq!(heap.read_string(external), Ok("abcdefgh"));
    assert_eq!(heap.read_string(inline), Ok("abcd"));
    heap.allocate_bytes(b"").unwrap();
}

#[test]
fn large_bytes_keep_their_contents_and_quota_after_collection_and_transfer() {
    let payload = vec![0xff; MAX_MANAGED_OBJECT_BYTES - MANAGED_SEQUENCE_HEADER_BYTES + 1];
    let charge = payload.len() + MANAGED_SEQUENCE_HEADER_BYTES;
    let actor = |id, limit| {
        ActorHeap::new(
            ActorId::new(id).unwrap(),
            HeapLimits::new(8, limit).unwrap(),
        )
        .unwrap()
    };
    let mut source = actor(81, charge);
    let bytes = source.allocate_bytes(&payload).unwrap();
    assert_eq!(source.allocated_bytes(), MANAGED_SEQUENCE_HEADER_BYTES);
    assert_eq!(
        source.allocate_bytes(b""),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
    let mut roots = [ManagedRoot::new(
        source.owner(),
        RootLocation::ActorState { slot: 0 },
        bytes.erase(),
    )];
    source.collect(&mut roots, charge * 2).unwrap();
    let live = roots[0].reference();
    assert_eq!(source.read_bytes(live.cast()).unwrap(), payload);
    let mut short = actor(82, charge - 1);
    assert_eq!(
        source.copy_message_graph_to(live, managed_bytes_semantic_id(), &mut short, 1, charge * 2),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
    assert_eq!(short.object_count(), 0);
    let mut target = actor(83, charge);
    let fragment = source
        .copy_message_graph_to(
            live,
            managed_bytes_semantic_id(),
            &mut target,
            1,
            charge * 2,
        )
        .unwrap();
    source.collect(&mut [], charge * 2).unwrap();
    assert_eq!(source.object_count(), 0);
    assert_eq!(
        target.read_bytes(fragment.root_reference().cast()).unwrap(),
        payload
    );
    assert_eq!(
        target.allocate_bytes(b""),
        Err(ManagedMemoryError::AllocationLimitExceeded)
    );
}
