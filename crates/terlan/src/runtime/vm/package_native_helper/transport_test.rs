use std::io::{BufReader, Cursor};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;

use super::helper_process::read_reply;
use super::transport::{read_message, write_message, Direction, Limits};
use crate::runtime::native_boundary::adapter_abi::{
    PUBLIC_ADAPTER_MAX_FRAME_BYTES, PUBLIC_ADAPTER_MAX_TRANSFER_BYTES,
};

const LIMITS: Limits = Limits {
    frame: PUBLIC_ADAPTER_MAX_FRAME_BYTES,
    transfer: PUBLIC_ADAPTER_MAX_TRANSFER_BYTES,
};

/// Both directions preserve binary payloads larger than a physical frame.
#[test]
fn helper_transport_round_trips_large_requests_and_replies() {
    let bytes = (0..1_420_000_usize * 8)
        .map(|index| (index % 251) as u8)
        .collect::<Vec<_>>();
    for (direction, message) in [
        (
            Direction::Call,
            format!("call 7 b3BlcmF0aW9u x:{}", STANDARD.encode(&bytes)),
        ),
        (
            Direction::Reply,
            format!("reply 7 1 ok_bytes {}", STANDARD.encode(&bytes)),
        ),
    ] {
        let mut wire = Vec::new();
        write_message(&mut wire, &message, 7, direction, LIMITS).expect("write large message");
        assert!(wire.split_inclusive(|byte| *byte == b'\n').count() > 1);
        assert!(wire
            .split_inclusive(|byte| *byte == b'\n')
            .all(|frame| frame.len() <= LIMITS.frame));
        let mut input = BufReader::with_capacity(13, Cursor::new(wire));
        assert_eq!(
            read_message(&mut input, direction, Some(7), LIMITS).expect("read large message"),
            Some(message)
        );
        assert!(read_message(&mut input, direction, None, LIMITS)
            .expect("read EOF")
            .is_none());
    }
}

#[test]
fn helper_transport_enforces_frame_message_and_binary_bounds() {
    let small = Limits {
        frame: 256,
        transfer: 768,
    };
    assert!(read_message(
        &mut Cursor::new(vec![b'x'; small.frame + 1]),
        Direction::Reply,
        None,
        small
    )
    .is_err());
    assert!(write_message(
        &mut Vec::new(),
        &"x".repeat(small.message() + 1),
        1,
        Direction::Reply,
        small
    )
    .is_err());
    // Several individually valid frames must not bypass the logical bound.
    let wire = (0..20)
        .map(|index| format!("reply_chunk 1 {index} 0 {}\n", STANDARD.encode([b'x'; 100])))
        .collect::<String>();
    assert!(read_message(&mut Cursor::new(wire), Direction::Reply, Some(1), small).is_err());
    for (wire, id) in [
        (
            format!(
                "reply 1 1 ok_bytes {}\n",
                STANDARD.encode(vec![0_u8; small.transfer + 1])
            ),
            1,
        ),
        ("reply 2 1 ok_bytes eA==\n".into(), 1),
        ("reply 1 1 ok_bytes eA==junk\n".into(), 1),
        ("reply 1 1 ok_bytes eA==".into(), 1),
    ] {
        assert!(read_reply(&mut Cursor::new(wire), id, small).is_err());
    }
}
