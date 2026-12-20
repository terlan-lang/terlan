//! Bounds and scalar boundaries for public byte-indexed string operations.

use super::super::{
    encode_string_utf8_byte_at_operation, encode_string_utf8_find_any_byte_operation,
    encode_string_utf8_slice_operation,
};
use super::*;

#[test]
fn string_utf8_find_any_byte_jumps_between_ascii_lexical_delimiters() {
    let mut heap = heap();
    let layouts = ManagedLayoutRegistry::default();
    let value = heap.allocate_string("λ🔥 alpha\nnext").expect("string");
    let candidates = heap.allocate_string(" /\n").expect("ASCII candidates");
    let operation = encode_string_utf8_find_any_byte_operation();

    let first = execute_managed_operation(
        &mut heap,
        &layouts,
        &operation,
        &[word(value), 0, word(candidates)],
    )
    .expect("find first delimiter");
    assert_eq!(i64::from_ne_bytes(first.to_ne_bytes()), 6);
    let newline = execute_managed_operation(
        &mut heap,
        &layouts,
        &operation,
        &[word(value), 7, word(candidates)],
    )
    .expect("find newline");
    assert_eq!(i64::from_ne_bytes(newline.to_ne_bytes()), 12);
    let absent = execute_managed_operation(
        &mut heap,
        &layouts,
        &operation,
        &[word(value), 13, word(candidates)],
    )
    .expect("missing delimiter");
    assert_eq!(i64::from_ne_bytes(absent.to_ne_bytes()), -1);
    assert!(!managed_abi_result_is_reference(&operation));
}

#[test]
fn byte_ranges_reject_overflow_and_partial_scalars_before_allocating() {
    let mut heap = heap();
    let layouts = ManagedLayoutRegistry::default();
    let text = heap.allocate_string("éx").unwrap();
    let slice = encode_string_utf8_slice_operation();
    for (start, length) in [
        (-1, 1),
        (0, -1),
        (4, 0),
        (3, 1),
        (2, i64::MAX),
        (i64::MAX, i64::MAX),
    ] {
        assert!(matches!(
            execute_managed_operation(&mut heap, &layouts, &slice, &[word(text), start, length]),
            Err(ManagedMemoryError::StringByteRange { .. })
        ));
    }
    for (start, length) in [(0, 1), (1, 0), (1, 1)] {
        assert_eq!(
            execute_managed_operation(&mut heap, &layouts, &slice, &[word(text), start, length]),
            Err(ManagedMemoryError::StringScalarBoundary { offset: 1 })
        );
    }
    let empty =
        execute_managed_operation(&mut heap, &layouts, &slice, &[word(text), 3, 0]).unwrap();
    assert_eq!(
        heap.read_string(reference(empty).cast::<ManagedString>())
            .unwrap(),
        ""
    );
    assert!(matches!(
        execute_managed_operation(
            &mut heap,
            &layouts,
            &encode_string_utf8_byte_at_operation(),
            &[word(text), 3]
        ),
        Err(ManagedMemoryError::StringByteRange { .. })
    ));
    assert_eq!(
        execute_managed_operation(
            &mut heap,
            &layouts,
            &encode_string_utf8_find_any_byte_operation(),
            &[word(text), 0, word(text)]
        ),
        Err(ManagedMemoryError::NonAsciiByteCandidates)
    );
}
