use super::*;

#[test]
fn collection_operations_borrow_exact_identities_and_reject_wrong_shapes() {
    let ids = [1, 2, 3].map(|byte| SemanticTypeId::from_bytes([byte; 16]));
    for (tag, count) in [
        (super::super::LIST_FIRST, 1),
        (LIST_REST_OPTION, 2),
        (MAP_TAKE, 3),
    ] {
        let mut encoded = multi_semantic_operation(tag, &ids[..count]);
        for flag in [0, 1] {
            encoded[7] = flag;
            let (operation, decoded) = decode(&encoded).unwrap();
            assert_eq!(operation, tag);
            assert_eq!(decoded, &ids.map(|id| id.bytes())[..count]);
            assert_eq!(
                decoded.as_flattened().as_ptr(),
                encoded[HEADER_BYTES..].as_ptr()
            );
        }
        let invalid = Err(ManagedMemoryError::InvalidAggregateAbi);
        for len in 0..encoded.len() {
            assert_eq!(decode(&encoded[..len]), invalid);
        }
        for index in [0, 4, 7] {
            encoded[index] ^= 0x80;
            assert_eq!(decode(&encoded), invalid);
            encoded[index] ^= 0x80;
        }
        encoded.extend_from_slice(&ids[0].bytes());
        assert_eq!(decode(&encoded), invalid);
    }
}
