use super::*;

#[test]
fn fresh_salts_and_exact_password_bytes() {
    let password = NativeValue::from("a test phrase with ü");
    let hash = || (PASSWORD_HASH.invoke)(std::slice::from_ref(&password)).unwrap();
    let first = hash();
    assert_ne!(first, hash());
    let verify = |value| (PASSWORD_VERIFY.invoke)(&[value, first.clone()]).unwrap();
    assert_eq!(verify(password), NativeValue::Bool(true));
    assert_eq!(
        verify(NativeValue::from("a test phrase with u")),
        NativeValue::Bool(false)
    );
}

#[test]
fn reject_bad_shapes_and_untrusted_costs() {
    assert!((PASSWORD_HASH.invoke)(&[]).is_err());
    assert!((PASSWORD_HASH.invoke)(&[NativeValue::Int(1)]).is_err());
    assert!((PASSWORD_VERIFY.invoke)(&[NativeValue::from("private")]).is_err());
    for invalid in [
        "",
        "$argon2id$v=19$m=19456,t=2,p=1$bad",
        "$argon2id$v=19$m=999999999,t=2,p=1$bad",
    ] {
        assert_eq!(
            (PASSWORD_VERIFY.invoke)(&[NativeValue::from("private"), NativeValue::from(invalid)])
                .unwrap(),
            NativeValue::Bool(false)
        );
    }
}
