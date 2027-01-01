# Crypto Native Ownership

The package owns maintained-provider calls for Ed25519, OS entropy, SHA-256
and HMAC-SHA256. The HMAC bindings pass UTF-8 key and message bytes to
`ring`. Signing returns the full tag as 64 lowercase hexadecimal characters.
Verification rejects other encodings and delegates comparison to `ring`.

`std.crypto.Aead` uses `ring` ChaCha20-Poly1305 with a fresh 12-byte nonce
from `getrandom` for each encryption. Supply a dedicated 32-byte key as
unpadded base64url. The wire value uses the same encoding for the nonce,
ciphertext and full tag in that order. Associated data is the exact UTF-8
context supplied by the caller. Opening returns no text until authentication
and UTF-8 validation both succeed. Never log keys or decrypted values.
Callers own key rotation, expiry, replay policy and payload limits.

`std.crypto.Hash.sha256` is an explicit native declaration, not a
compiler intrinsic. Text, bytes, and framed-field exports use the shared
copied-value binding registry; compiler and VM execution do not select hashing
behavior from source function names or a dedicated digest opcode.

SHA-256 remains implemented by `sha2`. Package code supplies only the documented
UTF-8, field-length, domain, and NUL-separator framing. The shared ABI validates
borrowed bytes and typed lists without payload coercion.

`std.crypto.Entropy.bytes` delegates to `getrandom`, accepts 1 through 4096
bytes, and returns only fully initialized output. OS failure propagates without
retry or a seeded fallback. Its security policy requires a native worker because
OS entropy acquisition can block. It does not encode tokens, access session
storage, or select a consumer's byte count or retry policy.

Filesystem hashes, artifact inventories, and their path-admission policy still
live in the legacy host dispatcher. Their migration is not complete and must
preserve streaming I/O, cancellation, and filesystem authority rather than
registering blocking file work as a nonblocking copied-value operation.

Tests cover standard vectors, binary and Unicode inputs, ordered framing,
wrong argument shapes, source-body authority, compiled Terlan package calls,
and rejection of the retired managed digest opcode.

`std.crypto.Password` delegates salt generation, Argon2id hashing and password
verification to RustCrypto on the native worker. The package accepts its own
PHC profile only. Changing that profile requires a compatibility and rehash
plan for existing records. Applications own password policy and rate limits.

## Self-hosted AEAD and passwords

Run `bash compiler/crypto-test.sh` from the Terlan root with a built
self-hosted compiler and cached Cargo dependencies. It builds the shared
worker in a temporary directory, runs the standard-library tests directly,
from a saved VM image and natively, and checks grant denial on each path.

Build the application worker with
`cargo build --locked -p terlan-crypto-native --bin terlan-crypto`.
Choose the smallest catalog your application needs. For password storage,
pass `--allow-native "$PWD/std/crypto/native/password.catalog" "$PWD/target/debug/terlan-crypto"`
to RunImage or the native launcher before `--`. For AEAD alone, substitute
`aead.catalog`. Adjust the helper path for a custom Cargo target directory.
Native builds also need the same grant and `--native-runtime "$PWD/compiler/vm/src"`
when invoking Compile.

The host accepts one grant per namespace. The `std.crypto` grant can coexist
with independent `std.http` and `std.package` grants. Applications using both
crypto APIs can combine their lists under one header in a trusted build directory.

```bash
cat std/crypto/native/aead.catalog > crypto.catalog
tail -n +2 std/crypto/native/password.catalog >> crypto.catalog
```

Use the combined file for that application's grant. The helper uses the
same package bindings for all three execution paths.
