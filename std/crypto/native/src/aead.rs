//! Authenticated UTF-8 envelopes over canonical unpadded base64url.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use terlan_runtime_abi::{BoundaryError, ErrorDomain, FromNativeValue, NativeBinding};

fn key(encoded: &str) -> Option<LessSafeKey> {
    if encoded.len() != 43 {
        return None;
    }
    let bytes = B64.decode(encoded).ok()?;
    UnboundKey::new(&CHACHA20_POLY1305, &bytes)
        .ok()
        .map(LessSafeKey::new)
}

fn failure() -> BoundaryError {
    BoundaryError::message(
        ErrorDomain::NativeBoundary,
        "authenticated encryption",
        "error[crypto.aead.seal]: encryption failed",
    )
}

/// Check the configured key before serving requests.
pub const AEAD_VALID_KEY: NativeBinding = NativeBinding {
    operation: "std.crypto.aead.valid_key",
    arity: 1,
    invoke: |args| {
        AEAD_VALID_KEY.validate_arity(args.len())?;
        Ok(key(<&str>::from_native(&args[0])?).is_some().into())
    },
};

/// Use a fresh OS nonce for every seal. Never return a partial ciphertext.
pub const AEAD_SEAL: NativeBinding = NativeBinding {
    operation: "std.crypto.aead.seal",
    arity: 3,
    invoke: |args| {
        AEAD_SEAL.validate_arity(args.len())?;
        let key = key(<&str>::from_native(&args[0])?).ok_or_else(failure)?;
        let context = <&str>::from_native(&args[1])?;
        let mut data = <&str>::from_native(&args[2])?.as_bytes().to_vec();
        let mut nonce = [0; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| failure())?;
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(context.as_bytes()),
            &mut data,
        )
        .map_err(|_| failure())?;
        Ok(B64.encode([nonce.as_slice(), &data].concat()).into())
    },
};

fn open(encoded: &str, context: &str, envelope: &str) -> Option<String> {
    let key = key(encoded)?;
    let mut data = B64.decode(envelope).ok()?;
    let (nonce, body) = data.split_at_mut_checked(NONCE_LEN)?;
    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    let message = key
        .open_in_place(nonce, Aad::from(context.as_bytes()), body)
        .ok()?;
    String::from_utf8(message.to_vec()).ok()
}

/// Return no plaintext on any decoding or authentication failure.
pub const AEAD_OPEN: NativeBinding = NativeBinding {
    operation: "std.crypto.aead.open",
    arity: 3,
    invoke: |args| {
        AEAD_OPEN.validate_arity(args.len())?;
        Ok(open(
            <&str>::from_native(&args[0])?,
            <&str>::from_native(&args[1])?,
            <&str>::from_native(&args[2])?,
        )
        .into())
    },
};

#[cfg(test)]
#[path = "aead_test.rs"]
mod tests;
