//! Local VM calls do not inherit the external worker's narrower wire vocabulary.

use super::*;
use crate::runtime::native_image::managed::{
    ManagedClosureDescriptor, ManagedClosureImageGeneration,
};
use crate::runtime::vm::bitstring::VmBitString;
use crate::runtime::vm::NativeClosureValue;
use std::sync::Arc;

fn package(arguments: Vec<ReplValue>) -> PureNativeCapabilityRequest {
    PureNativeCapabilityRequest {
        capability: "package-native".into(),
        operation: "test.external.operation".into(),
        arguments: vec![],
        package_arguments: Some(arguments),
        result_type: TvmBoundaryType::Unit,
    }
}

#[test]
fn built_in_arguments_are_borrowed_without_cloning() {
    let request = PureNativeCapabilityRequest {
        capability: "stdio".into(),
        operation: "std.io.console.println".into(),
        arguments: vec![NativeBoundaryTerm::Text("line".into())],
        package_arguments: None,
        result_type: TvmBoundaryType::Unit,
    };
    assert!(matches!(
        request.boundary_arguments().unwrap(),
        std::borrow::Cow::Borrowed(_)
    ));
    assert_eq!(
        request.boundary_arguments().unwrap().as_ref(),
        request.arguments
    );
}

#[test]
fn wire_conversion_uses_typed_package_values_not_stale_wire_fields() {
    let mut request = package(vec![ReplValue::Tuple(vec![
        ReplValue::Int(7),
        ReplValue::String("value".into()),
        ReplValue::Map(vec![(
            ReplValue::Int(1),
            ReplValue::String("mapped".into()),
        )]),
    ])]);
    request.arguments = vec![NativeBoundaryTerm::Int(0)];
    assert_eq!(
        request.boundary_arguments().unwrap().as_ref(),
        &[NativeBoundaryTerm::Tuple(vec![
            NativeBoundaryTerm::Int(7),
            NativeBoundaryTerm::Text("value".into()),
            NativeBoundaryTerm::Map(vec![(
                NativeBoundaryTerm::Int(1),
                NativeBoundaryTerm::Text("mapped".into())
            )]),
        ])]
    );
    assert!(request.package_arguments.is_some());
}

#[test]
fn unsupported_external_values_remain_vm_owned_and_do_not_leak_in_errors() {
    let closure = ReplValue::Closure(Arc::new(NativeClosureValue {
        descriptor: Arc::new(
            ManagedClosureDescriptor::new(
                ManagedClosureImageGeneration::new([7; 32]).unwrap(),
                1,
                vec![],
                vec![TvmBoundaryType::Unit],
                vec![TvmBoundaryType::String],
            )
            .unwrap(),
        ),
        captures: vec![ReplValue::String("private-payload".into())].into_boxed_slice(),
    }));
    for value in [
        closure,
        ReplValue::Set(vec![ReplValue::String("private-payload".into())]),
        ReplValue::BitString(VmBitString::from_bytes([0xa0], 3).unwrap()),
    ] {
        let request = package(vec![ReplValue::Tuple(vec![ReplValue::Map(vec![(
            ReplValue::String("private-payload".into()),
            value,
        )])])]);
        let original = request.package_arguments.clone();
        let error = request.boundary_arguments().unwrap_err();
        assert!(error.starts_with("error[pure_native_capability_argument]"));
        assert!(!error.contains("private-payload"));
        assert_eq!(request.package_arguments, original);
    }
}

#[test]
fn targeted_sql_requires_a_receiver_even_for_zero_placeholders() {
    use crate::runtime::native_image::control::{
        TVM_SQL_CAPABILITY_PREFIX_WORDS, TVM_TARGETED_SQL_CAPABILITY_TAG,
    };
    let mut operands = vec![0; TVM_SQL_CAPABILITY_PREFIX_WORDS];
    operands[0] = TVM_TARGETED_SQL_CAPABILITY_TAG;
    assert!(validate_capability_arguments(&operands)
        .unwrap_err()
        .to_string()
        .contains("missing SQL receiver"));
    operands[TVM_SQL_CAPABILITY_PREFIX_WORDS - 1] = 1;
    assert!(validate_capability_arguments(&operands).is_err());
}

#[test]
fn tcp_frames_use_exact_arity_and_reserved_tags_stay_retired() {
    use crate::runtime::native_image::control::tcp::Operation;
    for (operation, arity) in [
        (Operation::TcpListen, 1),
        (Operation::TcpListenWithBacklog, 2),
        (Operation::TcpConnect, 3),
        (Operation::TcpAccept, 2),
        (Operation::TcpLocalPort, 1),
        (Operation::TcpSend, 2),
        (Operation::TcpReceive, 3),
        (Operation::TcpClose, 1),
        (Operation::TcpCloseListener, 1),
    ] {
        let decoded = Operation::from_tag(operation as i64).unwrap();
        assert_eq!(decoded as i64, operation as i64);
        assert_eq!(Operation::CAPABILITY, "network");
        let mut words = vec![0; 4 + arity];
        words[0] = operation as i64;
        assert!(validate_capability_arguments(&words).is_ok());
        assert!(validate_capability_arguments(&words[0..words.len() - 1]).is_err());
        words.push(0);
        assert!(validate_capability_arguments(&words).is_err());
    }
    for tag in [7, 67, 68, 69, 70, 71, 72, 73] {
        assert!(Operation::from_tag(tag).is_none());
    }
}
