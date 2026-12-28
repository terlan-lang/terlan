use super::*;

#[test]
fn digest_rejects_wrong_arity_and_value_types() {
    for args in [
        vec![],
        vec![NativeValue::Unit],
        vec![NativeValue::Int(0)],
        vec![NativeValue::Bytes(vec![])],
        vec![
            NativeValue::String("x".into()),
            NativeValue::String("y".into()),
        ],
    ] {
        assert!((MD5.invoke)(&args).is_err());
    }
}

#[test]
fn digest_preserves_owned_result_shape() {
    assert_eq!(
        (MD5.invoke)(&["abc".into()]).unwrap(),
        NativeValue::from("900150983cd24fb0d6963f7d28e17f72")
    );
}
