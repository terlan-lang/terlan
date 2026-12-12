# Preserve positional call slots in syntax serialization

`SyntaxExprOutput.arg_names` is parallel to the supplied arguments. Its old
serialization predicate omitted any vector containing only positional markers,
so `[None]` became `[]` after decoding. Default-aware receiver checking then
reported a missing argument for a supplied positional value.

Omit only genuinely empty vectors. Nonempty positional slots now survive exact
syntax-output round trips. The new regression covers ordinary, nested, receiver
and named calls and compares the complete restored module with the parsed module.
This preserves information already present in the in-memory syntax representation.

A first attempt at serialized source reuse exposed the defect while compiling
`std.js.Array`: `array.get_at(index)` incorrectly reported missing `index` after
a cache hit. This was not evidence that the original uncached receiver checker
rejected that call. The failed attempt is recorded in
`target/compiler-push-2026-12-12/source-cache-first-attempt.json`.

With the serialization fix and bounded source cache, all 14 selected compiler
tests pass: exact syntax round trip, browser DOM execution, script identities,
and standard-interface loading including changed bytes and inherited fields.
Strict native-codegen compiler-library Clippy passes. The combined test suite
took 155.20 seconds; full candidate admission remains required.
Logs: `source-cache-integration.log` and `source-cache-clippy.log` in the same
evidence directory.
