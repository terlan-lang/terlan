# Standard encoding

`std.encoding.Base64` encodes UTF-8 strings and arbitrary byte buffers in
Terlan. Both the standard and URL-safe encoders produce canonical padding.
Use `encode_url_unpadded_bytes` for fields such as HTTP session identifiers
that explicitly omit padding.

Both decoders require complete quartets. They reject whitespace, digits
from the other alphabet, misplaced padding and nonzero unused bits.
`decode_bytes` and `decode_url_bytes` preserve every octet. The text decoders
also validate UTF-8 before returning a string.

A malformed encoding returns a `Base64Error` with code `base64.decode`.
Its byte offset identifies the invalid digit or the start of an incomplete
quartet. Invalid decoded text returns `base64.utf8` with offset zero.
Neither error exposes partial output.

`Base64Test.terl` checks independent vectors and malformed input.
`Base64PropertyTest.terl` round-trips text and the full octet range.
The compiler test suite compares direct execution with saved images.
The native suite also checks all short input lengths, block boundaries
and a 300,000-byte binary round trip.

## Legacy integrity checks

`std.encoding.Md5` uses RustCrypto through the native boundary.
`Md5Test.terl` covers the compatibility API. Never use MD5 for a security
decision.
