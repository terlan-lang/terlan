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

## C++ selector catalogs

For a native API that takes operation and parameter names as strings,
`terlc bind cpp` accepts a top-level `selector_catalogs` array. Each entry
identifies a manifest-relative JSON file, a generated provider module, a
module prefix, a factory and the provider function for each member kind.

```json
{
  "path": "operations.json",
  "provider": "example.Request",
  "module_prefix": "example.ops",
  "factory": "open",
  "members": {
    "integer": { "function": "set_integer", "prefix": "set_" }
  }
}
```

The catalog contains an array of operation records. For example,

```json
[
  {
    "name": "sample_op",
    "members": [
      { "name": "count", "kind": "integer", "documentation": "Number of samples." }
    ]
  }
]
```

This generates `example.ops.SampleOp.new` and `set_count`. Each wrapper
binds the provider's `selector: String` argument to the operation or member
name. Other arguments, defaults and return types come from the reviewed
public native declaration. Expansion adds the provider and its referenced
opaque types to the imports and produces ordinary Terlan compositions.
The catalog cannot supply function bodies or C++ symbols. Missing mappings,
colliding module names and invalid selectors fail generation.

## C++ constructor test data

An argument of a constructor may supply a typed JSON `sample` for generated
lifecycle tests. For example, `{"name":"labels","ty":"List[Int]","sample":[0,1]}`
passes two labels when the default one-element test input would be invalid.
Samples support `Bool`, `Int`, finite `Float`, restricted ASCII `String`
(letters, digits, spaces and `_.-/`), `List[Int]` and `List[Float]`. They
have no effect on public defaults or on the native ABI.

## Non-Goals

The generator is not a C++ reflection system, a raw FFI escape hatch, or a way
to smuggle unchecked pointers into Terlan. Native code remains behind
NativeBoundary capability checks and typed resource handles.

## Concrete C++ type families

An optional `template_families` array pairs concrete C++ types with names
in Terlan. A family reuses a reviewed provider function with a
`selector: String` argument. Its `functions` object maps each provider
function to a public name prefix. For example,

```json
{
  "dispatch": "transform",
  "provider": "example.Native",
  "module": "example.Transforms",
  "functions": { "apply": "", "differentiate": "gradient_" },
  "owned_base": { "name": "lib::Transform", "args": ["double"] },
  "types": {
    "linear": { "name": "lib::Linear", "args": ["double"] },
    "normalized": { "name": "lib::Normalize", "args": [
      { "name": "lib::Policy", "args": [] }, 2
    ] }
  }
}
```

This generates `linear`, `gradient_linear`, `normalized` and
`gradient_normalized`. Type names must be C++ identifier paths. An empty
argument array requests the template defaults. Nested types and unsigned
integer arguments are supported. The declaration must be visible before
including the generated `terlan_template_families.hpp`. Its
`terlan_templates::visit_transform(key, visitor)` calls the visitor with
a tag whose `type` is the selected concrete type. All alternatives must
have compatible return types. Unknown keys throw `std::invalid_argument`
inside C++ and must be covered by the adapter's exception policy.

When `owned_base` is supplied, `make_transform(key, args...)` forwards
constructor arguments to the selected type and returns a
`std::unique_ptr` to the specified base. The C++ compiler verifies the
conversion and virtual destructor. The public interface retains the
provider's resource and scheduling conventions. Packages without type
families receive no additional header.

### Accessor families

A family may declare `accessors` in place of `types` to expose C++ methods
that return values on const objects and mutable references on writable
objects. The compiler emits the Terlan wrappers and a single C++ visitor
for the reviewed method names. For example,

```json
{
  "dispatch": "coordinate",
  "provider": "example.Native",
  "module": "example.Coordinates",
  "functions": { "read": "", "write": "set_" },
  "accessors": {
    "position": { "method": "Position" },
    "second_angle": {
      "method": "Angle", "index": 2,
      "receivers": ["lib::DoublePole::State"]
    }
  }
}
```

The C++ adapter calls
`terlan_templates::visit_coordinate<Result>(key, object, visitor)`.
Pass a const object to read a value or a mutable object to let the
visitor assign through a reference. The visitor must return a result
compatible with `Result`. Raw pointers and references are disallowed as
results. Omitting `index` invokes a zero-argument method. The optional
index is an unsigned integer literal. A receiver list limits the call
to those concrete types at compile time. An absent receiver list makes
the method available on every instantiated type. An unknown key or a
key unavailable for that receiver throws `std::invalid_argument`.
The adapter owns input validation and exception handling. Accessor
families cannot specify `owned_base`.

For runtime arguments, set `arguments` to a positive integer on the
accessor family. The compiler checks the argument count in C++ and forwards
the adapter's arguments to the selected method. For instance, a family with
`"dispatch": "distance"`, `"arguments": 1` and
`"accessors": {"minimum": {"method": "MinDistance"}}` allows the adapter
to call

```cpp
auto distance = terlan_templates::visit_distance<double>(
    key, node, [](double value) { return value; }, query);
```

C++ resolves the overload using the type of `query`. A point and another
tree node can share the same family. A visitor that writes into an owned
output buffer can use `void` as the result type. The provider still
controls the public argument types and any checked conversions. A fixed
`index` and runtime arguments cannot be combined.

### Generated declaration names

The generator checks Terlan function and argument names after expanding
the families and before writing output. The lexer recognizes ordinary
identifiers. For keyword tokens the parser checks the declaration
position so contextual names remain usable. If a C++ method name is
reserved in Terlan, choose a public name such as `is_after` and retain
the original C++ symbol and native operation in the manifest.
