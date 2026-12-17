use super::*;
use crate::runtime::native_image::managed::encode_list_from_elements_operation;
use crate::terlan_syntax::span::Span;
use crate::terlan_typeck::{CoreEffectSet, CoreExpr};

#[test]
fn bytes_from_empty_list_uses_the_byte_list_semantic() {
    let call = CoreIntrinsicCall {
        id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmBytesFromList),
        args: vec![CoreExpr::List(Vec::new())],
        return_type: CoreType::Named("std.vm.Bytes.Bytes".to_string()),
        effects: CoreEffectSet {
            effects: vec!["pure".to_string()],
        },
        span: Span::new(0, 1),
    };

    let lowered = lower_bytes_intrinsic(
        &call,
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
        &Default::default(),
    )
    .expect("lower bytes from empty list");
    let NativeExpr::ManagedOperation { args, .. } = lowered else {
        panic!("bytes intrinsic operation")
    };
    let NativeExpr::ManagedOperation { encoded, args } = &args[0] else {
        panic!("typed empty byte list")
    };
    let list_type = CoreType::List(Box::new(CoreType::Int));
    let semantic =
        SemanticTypeId::from_canonical(&list_type.contract_text()).expect("byte list semantic");
    assert_eq!(
        encoded.as_ref(),
        encode_list_from_elements_operation(semantic)
    );
    assert!(args.is_empty());
}
