use super::*;
use terlan_runtime_abi::NativeValue;

#[test]
fn authenticate_every_byte_and_context() {
    let key = B64.encode([1u8; 32]);
    let args = [key.clone().into(), "cookie".into(), "é\0x".into()];
    let encrypted = (AEAD_SEAL.invoke)(&args).unwrap();
    assert_ne!(encrypted, (AEAD_SEAL.invoke)(&args).unwrap());
    let NativeValue::String(text) = encrypted else {
        panic!()
    };
    assert_eq!(open(&key, "cookie", &text).as_deref(), Some("é\0x"));
    assert_eq!(open(&key, "session", &text), None);
    let bytes = B64.decode(&text).unwrap();
    for i in 0..bytes.len() {
        let mut changed = bytes.clone();
        changed[i] ^= 1;
        assert_eq!(open(&key, "cookie", &B64.encode(changed)), None);
        assert_eq!(open(&key, "cookie", &B64.encode(&bytes[..i])), None);
    }
}

#[test]
fn bindings_reject_bad_inputs() {
    assert_eq!(
        (AEAD_VALID_KEY.invoke)(&["short".into()]).unwrap(),
        false.into()
    );
    assert!((AEAD_SEAL.invoke)(&["short".into(), "".into(), "".into()]).is_err());
    assert!((AEAD_OPEN.invoke)(&[]).is_err());
    assert_eq!(
        (AEAD_OPEN.invoke)(&[B64.encode([0; 32]).into(), "".into(), "!".into()]).unwrap(),
        Option::<String>::None.into()
    );
}
