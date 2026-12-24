use super::*;

fn binding() -> VmStorageBinding {
    VmStorageBinding::from_parts(
        "primary".to_string(),
        Some([7; 32]),
        if cfg!(windows) {
            PathBuf::from(r"C:\terlan\storage")
        } else {
            PathBuf::from("/srv/terlan/storage")
        },
    )
    .unwrap()
}

fn admission() -> VmSealedShardImage {
    VmSealedShardImage::new("test-image", [3; 32])
        .unwrap()
        .with_continuations(vec![7, 11])
}

#[test]
fn request_codec_round_trips_all_production_operations() {
    let requests = [
        Request::Run {
            image: PathBuf::from("application.tvm"),
            entry: "app.main".to_string(),
            result_mode: RunResultMode::Script,
            program_arguments: vec!["--flag".to_string(), "value\nwith-newline".to_string()],
            storage_bindings: vec![binding()],
        },
        Request::Load {
            image: PathBuf::from("load.tvm"),
        },
        Request::SupportBundle {
            image: PathBuf::from("support.tvm"),
        },
        Request::TestSuite(ShardTestSuiteRequest {
            image: PathBuf::from("suite.tvm"),
            entries: vec![
                ShardTestEntry {
                    assertion_entry: "tests.$test_assertions_passes".to_string(),
                    fallback_entry: "tests.passes".to_string(),
                },
                ShardTestEntry {
                    assertion_entry: "tests.$test_assertions_fails".to_string(),
                    fallback_entry: "tests.fails".to_string(),
                },
            ],
            helper_environment: vec![
                ("package-a".to_string(), PathBuf::from("helpers/package-a")),
                ("package-b".to_string(), PathBuf::from("helpers/package-b")),
            ],
            benchmark: Some((3, 11)),
            capture_case_entries: true,
            timing_origin_ms: Some(1_750_000_000_123),
        }),
        Request::MemoryFaultProbe,
        Request::AbortProbe,
    ];
    for request in requests {
        let encoded = encode_request(&request).unwrap();
        assert_eq!(decode_request(&encoded).unwrap(), request);
    }
}

#[test]
fn response_codec_preserves_output_and_application_failure() {
    let output = vec!["first".to_string(), "second\nline".to_string()];
    let response = OperationResponse {
        admission: admission(),
        fields: output.clone(),
    };
    assert_eq!(
        decode_response(&encode_response(Ok(response.clone())).unwrap()).unwrap(),
        Reply::Success(response)
    );
    // The operation may itself report a protocol error. Only the envelope
    // status and a complete decode can decide whether the child crashed.
    let error = "error[execution_shard.protocol]: rejected TVMSHRS2";
    let mut encoded = encode_response(Err(error.into())).unwrap();
    assert_eq!(
        decode_response(&encoded).unwrap(),
        Reply::Failure(error.into())
    );
    encoded.push(0);
    assert_eq!(
        decode_response(&encoded).unwrap_err().code(),
        "execution_shard.protocol"
    );
}

#[test]
fn response_boundary_is_exact_even_when_user_bytes_contain_a_frame() {
    let mut inner = Vec::new();
    write_response(&mut inner, b"nested").unwrap();
    let mut stream = inner.clone();
    write_response(&mut stream, &inner).unwrap();
    assert_eq!(
        split_response(&stream).unwrap(),
        (inner.as_slice(), inner.as_slice())
    );
    for size in 0..inner.len() {
        assert!(split_response(&inner[..size]).is_err());
    }
    let mut broken = inner.clone();
    broken[0] ^= 1;
    assert!(split_response(&broken).is_err());
    broken = inner.clone();
    broken.push(0);
    assert!(split_response(&broken).is_err());
    let last = inner.len() - 4;
    inner[last..].copy_from_slice(&((MAX_FRAME_BYTES as u32) + 1).to_le_bytes());
    assert!(split_response(&inner).unwrap_err().contains("exceeds"));
}

#[test]
fn aggregate_payload_must_fit_even_when_each_field_is_valid() {
    let report = OperationResponse {
        admission: admission(),
        fields: vec!["x".repeat(MAX_FIELD_BYTES); 2],
    };
    let error = encode_response(Ok(report)).unwrap_err();
    assert_eq!(error.code(), "execution_shard.protocol");
    assert!(error.contains("payload exceeds"));
}

#[test]
fn protocol_read_failure_keeps_the_io_cause_and_crash_phase() {
    use std::error::Error;
    let error = read_frame(&[][..], REQUEST_MAGIC).unwrap_err();
    let mut lifecycle = ProcessShardLifecycle::new("broken-frame").unwrap();
    let error = lifecycle.crash(error);
    assert_eq!(error.code(), "execution_shard.protocol");
    let source = error.source().unwrap().source().unwrap();
    assert_eq!(
        source.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::UnexpectedEof
    );
    assert_eq!(lifecycle.supervisor.phase(), VmShardPhase::RestartBackoff);
}

#[test]
fn application_output_policy_separates_runs_tests_and_protocol_operations() {
    let run = Request::Run {
        image: PathBuf::from("application.tvm"),
        entry: "app.main".to_string(),
        result_mode: RunResultMode::Script,
        program_arguments: Vec::new(),
        storage_bindings: Vec::new(),
    };
    let suite = Request::TestSuite(ShardTestSuiteRequest {
        image: PathBuf::from("suite.tvm"),
        entries: Vec::new(),
        helper_environment: Vec::new(),
        benchmark: None,
        capture_case_entries: false,
        timing_origin_ms: None,
    });

    assert_eq!(
        application_output_policy(&run),
        ApplicationOutputPolicy::Return
    );
    assert_eq!(
        decode_request(&encode_request(&suite).unwrap()).unwrap(),
        suite
    );
    assert_eq!(
        application_output_policy(&suite),
        ApplicationOutputPolicy::Discard
    );
    for request in [
        Request::Load {
            image: PathBuf::from("load.tvm"),
        },
        Request::SupportBundle {
            image: PathBuf::from("support.tvm"),
        },
        Request::MemoryFaultProbe,
        Request::AbortProbe,
    ] {
        assert_eq!(
            application_output_policy(&request),
            ApplicationOutputPolicy::Reject
        );
    }
}

#[test]
fn process_crash_enters_the_shared_restart_state_machine() {
    let mut lifecycle = ProcessShardLifecycle::new("test-process-41").unwrap();
    let rendered = lifecycle.crash("error[execution_shard.crash]: signal 11".to_string());

    assert_eq!(
        lifecycle.supervisor.phase(),
        crate::runtime::vm::execution_shard_supervisor::VmShardPhase::RestartBackoff
    );
    assert_eq!(lifecycle.supervisor.restart_count(), 1);
    assert!(rendered.contains("lifecycle_phase=RestartBackoff"));

    lifecycle.restart_after_backoff().unwrap();
    assert_eq!(
        lifecycle.supervisor.phase(),
        crate::runtime::vm::execution_shard_supervisor::VmShardPhase::Admitting
    );
}

#[test]
fn persistent_admissions_advance_epochs_and_attach_crash_evidence() {
    let mut lifecycle = ProcessShardLifecycle::new("persistent-test").unwrap();
    let first = admission();
    lifecycle.admit_persistent(first.clone()).unwrap();
    assert_eq!(lifecycle.supervisor.epoch().unwrap().as_u64(), 1);
    assert_eq!(lifecycle.supervisor.image(), Some(&first));

    let second = VmSealedShardImage::new("replacement", [9; 32])
        .unwrap()
        .with_continuations(vec![13]);
    lifecycle.admit_persistent(second.clone()).unwrap();
    assert_eq!(lifecycle.supervisor.epoch().unwrap().as_u64(), 2);
    assert_eq!(lifecycle.supervisor.image(), Some(&second));

    lifecycle.crash("error[execution_shard.crash]: signal 11".to_string());
    let crash = lifecycle.supervisor.last_crash().unwrap();
    assert_eq!(crash.epoch.unwrap().as_u64(), 2);
    assert_eq!(
        crash.native_image.as_ref().unwrap().image_identity,
        "replacement"
    );
}

#[test]
fn persistent_process_can_stop_before_or_after_admission() {
    let mut empty = ProcessShardLifecycle::new("empty-test").unwrap();
    empty.stop_persistent().unwrap();
    assert_eq!(empty.supervisor.phase(), VmShardPhase::Stopped);

    let mut admitted = ProcessShardLifecycle::new("admitted-test").unwrap();
    admitted.admit_persistent(admission()).unwrap();
    admitted.stop_persistent().unwrap();
    assert_eq!(admitted.supervisor.phase(), VmShardPhase::Stopped);
}

#[test]
fn framed_protocol_rejects_trailing_and_oversized_input() {
    let mut frame = Vec::new();
    write_frame(&mut frame, REQUEST_MAGIC, b"payload").unwrap();
    assert_eq!(
        read_frame(frame.as_slice(), REQUEST_MAGIC).unwrap(),
        b"payload"
    );
    frame.push(0);
    assert!(read_frame(frame.as_slice(), REQUEST_MAGIC)
        .unwrap_err()
        .contains("trailing frame bytes"));

    let mut oversized = REQUEST_MAGIC.to_vec();
    oversized.extend_from_slice(&((MAX_FRAME_BYTES as u32) + 1).to_le_bytes());
    assert!(read_frame(oversized.as_slice(), REQUEST_MAGIC)
        .unwrap_err()
        .contains("exceeds"));
}

#[test]
fn captured_output_retains_its_independent_limit() {
    let payload = b"native actor trace";
    assert_eq!(
        read_bounded(payload.as_slice(), payload.len()).unwrap(),
        payload
    );
    assert!(read_bounded(payload.as_slice(), payload.len() - 1)
        .unwrap_err()
        .contains("output exceeded"));
    assert!(write_frame(
        std::io::sink(),
        RESPONSE_MAGIC,
        &vec![0; MAX_FRAME_BYTES + 1]
    )
    .unwrap_err()
    .contains("exceeds"));
}

#[test]
fn live_stderr_preserves_split_scalars_and_rejects_invalid_utf8() {
    let text = "a🚀€ț";
    for split in 1..text.len() {
        let (prefix, suffix) = text.as_bytes().split_at(split);
        let mut output = Vec::new();
        forward_diagnostics(prefix.chain(suffix), &mut output).unwrap();
        assert_eq!(output, text.as_bytes());
    }
    for bytes in [[0xff], [0xe2]] {
        assert!(forward_diagnostics(bytes.as_slice(), std::io::sink())
            .unwrap_err()
            .contains("UTF-8"));
    }
}

#[test]
fn live_stderr_stops_reading_when_the_sink_breaks() {
    struct Closed;
    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut input = std::io::repeat(b'x').take(MAX_FRAME_BYTES as u64 + 1);
    let error = forward_diagnostics(&mut input, Closed).unwrap_err();
    assert!(error.contains("execution_shard.capture"), "{error}");
    assert!(input.limit() > 0);
}

#[test]
fn protocol_revalidates_storage_authority_in_the_child() {
    let mut request = encode_request(&Request::Run {
        image: PathBuf::from("app.tvm"),
        entry: "main".to_string(),
        result_mode: RunResultMode::Discard,
        program_arguments: Vec::new(),
        storage_bindings: vec![binding()],
    })
    .unwrap();
    let name = request
        .windows("primary".len())
        .position(|window| window == b"primary")
        .unwrap();
    request[name] = b'P';
    assert!(decode_request(&request)
        .unwrap_err()
        .contains("canonical lowercase name"));
}

#[cfg(unix)]
#[test]
fn protocol_preserves_non_utf8_paths() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let path = PathBuf::from(OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0xff]));
    let request = Request::Load {
        image: path.clone(),
    };
    let decoded = decode_request(&encode_request(&request).unwrap()).unwrap();
    assert_eq!(decoded, Request::Load { image: path });
}
