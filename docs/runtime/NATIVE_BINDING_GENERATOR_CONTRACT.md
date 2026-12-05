# Native Binding Generator Contract

The native binding generator exists to make native libraries usable from Terlan
without exposing unchecked native values directly to source code.

## Boundary Shape

The binding model is:

```text
Terlan package
-> NativeBoundary manifest
-> Rust adapter
-> cxx/bindgen/C ABI wrapper
-> native library
```

C and C++ bindings must start from a curated wrapper surface. Rust bindings may
start from the compiler's conservative rustdoc projection; anything outside
that representation-safe subset still requires a curated adapter. This matches
the practical model used by Python libraries through CPython extensions,
pybind11, Cython, SWIG, or stable C ABI shims: unsafe ownership and lifecycle
semantics are declared by an adapter contract, never guessed.

The compiler-owned conformance fixture is deliberately package-neutral. It
proves that an ordinary C++ project can expose a curated, metadata-described
surface through a generated `cxx` package and a Terlan consumer. Real packages
remain external repositories; in particular, PyTorch support belongs to the
separate future `terlan-pytorch` repository and must not introduce `torch`
namespaces or LibTorch dependencies into the compiler.

## Supported Inputs

The generator may accept these input shapes:

- Rust adapter contract
- `cxx::bridge` module
- C header
- C ABI shim
- explicit binding manifest
- a resolved Rust crate public API extracted through rustdoc JSON

`terlc bind native --crate <name>[@version]` is crate-generic. Cargo owns
registry resolution and rustdoc owns macro expansion, re-export resolution, and
the public item graph. The generator does not contain a crate-name allowlist.
It records the exact resolved version and emits a stable skipped-symbol report
for every public callable outside the safe automatic projection.

Automatic Rust projection is deliberately conservative. Primitive values,
owned strings, copied string/slice views, lists, options, results, products, and
opaque local nominal types can be represented. Unsafe and async functions,
owned receivers, unconstrained generics, borrowed nominal returns, raw pointers,
and external types require an explicit curated adapter contract.

Every accepted input must declare module identity, function identity, arity,
argument types, return type, blocking policy, resource policy, error mapping,
cleanup hooks, ownership transfer, and thread-affinity rules.

## Rejected Inputs

The generator must reject unsupported native shapes predictably:

- arbitrary C++ templates
- inheritance-heavy APIs
- overloads without explicit names
- exceptions crossing the boundary
- raw pointers crossing into Terlan
- inferred lifetime ownership
- guessed thread-affinity rules
- unchecked native handles
- untyped errors
- silent omission of public Rust callables

## Generated Surface

The generator must produce:

- Terlan module signatures
- opaque/resource handle types
- ownership, transfer, cleanup, and stale-handle metadata
- primitive conversions
- string conversions
- enum conversions
- struct conversions
- vector conversions
- `Option` conversions
- `Result` conversions
- typed error values
- NativeBoundary metadata
- conformance tests through the Rust adapter
- generated documentation with maintainer overrides

Conformance tests must call through the Rust adapter. They must not mock the
native library as a substitute for validating the binding boundary.

## Helper Transport

The VM and generated C/C++ helpers share the same transport codec. Physical
frames remain bounded to 1 MiB; one call may transfer an owned buffer up to
16 MiB. Larger logical messages use ordered, request-correlated `chunk` and
`reply_chunk` frames. Both endpoints reject oversized frames, excessive total
data, interrupted transfers, invalid encodings, and mismatched chunk identities.
Incomplete or malformed replies close the VM's helper connection so leftover
bytes cannot become another call's reply.

For compatibility, the VM streams legacy `ok_bytes` and `result_ok_bytes`
replies directly through a bounded base64 decoder. This exception does not
increase the control-frame limit or buffer an entire encoded binary line.
Helpers receiving large arguments must be regenerated with the current binding
generator; older helpers understand only single-frame requests.

## Dispatcher Families

An explicit manifest may use `function_families` inside a module when multiple
dispatcher functions share the same role, arguments, return type, resource
policy, StableIValue stack, and ABI version. Each member still declares its
public name, native operator and overload, and documentation. The generator
expands families before normal validation and writes the normalized generated
manifest as ordinary functions, so family members receive exactly the same
ownership, symbol, operation-identity, and documentation checks as handwritten
function entries.

Families are public by default. A family may set `visibility` to `private` when
its expanded members are implementation leaves behind public `terlan_body`
facades; the normalized manifest preserves that visibility and the generated
Terlan declarations omit `pub` for those members.

Families are compression, not inference. They cannot guess overloads, argument
types, defaults, output ownership, or native symbols from a C++ library.

## Non-Goals

The generator is not a C++ reflection system, a raw FFI escape hatch, or a way
to smuggle unchecked pointers into Terlan. Native code remains behind
NativeBoundary capability checks and typed resource handles.
