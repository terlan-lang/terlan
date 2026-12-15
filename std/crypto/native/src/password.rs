//! Password storage using the pinned RustCrypto Argon2id profile.
use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use terlan_runtime_abi::{BoundaryError, ErrorDomain, FromNativeValue, NativeBinding, NativeValue};

/// Generate a fresh salt and return a self-contained PHC string.
pub const PASSWORD_HASH: NativeBinding = NativeBinding {
    operation: "std.crypto.password.hash",
    arity: 1,
    invoke: |args| {
        PASSWORD_HASH.validate_arity(args.len())?;
        let password = <&str>::from_native(&args[0])?;
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|phc| NativeValue::from(phc.to_string()))
            .map_err(|_| {
                BoundaryError::message(
                    ErrorDomain::NativeBoundary,
                    "password hashing",
                    "error[crypto.password.hash]: password hashing failed",
                )
            })
    },
};

/// Verify only this package's profile. Never allocate from arbitrary PHC cost parameters.
pub const PASSWORD_VERIFY: NativeBinding = NativeBinding {
    operation: "std.crypto.password.verify",
    arity: 2,
    invoke: |args| {
        PASSWORD_VERIFY.validate_arity(args.len())?;
        let password = <&str>::from_native(&args[0])?;
        let encoded = <&str>::from_native(&args[1])?;
        let valid = encoded.len() == 97
            && encoded.starts_with("$argon2id$v=19$m=19456,t=2,p=1$")
            && PasswordHash::new(encoded).is_ok_and(|hash| {
                if hash.hash.as_ref().is_none_or(|digest| digest.len() != 32) {
                    return false;
                }
                Argon2::default()
                    .verify_password(password.as_bytes(), &hash)
                    .is_ok()
            });
        Ok(NativeValue::Bool(valid))
    },
};

#[cfg(test)]
#[path = "password_test.rs"]
mod tests;
