# Bind Command Context

This module owns `terlc bind`, the package-binding generator surface.

## Responsibilities

- Generate package-owned language and native adapter surfaces.
- Validate command-local arguments and structured metadata before writing any
  partial binding.
- Report stable diagnostics for unsupported native shapes and unavailable
  generator backends.

## Current Scope

The current binding command owns five deterministic generator surfaces:

```sh
terlc bind native --crate <crate>[@version] --out generated/package
terlc bind typescript --input bindings/Host.d.ts --namespace app.host --out generated/host
terlc bind typescript --manifest bindings/inputs.json --out generated/package
terlc bind js-dom --manifest std/js/manifests/std_js_dom_inputs.json --out generated/std-js
terlc bind cpp --manifest cpp-project/native-binding.json --out generated/cpp-project
terlc bind c --manifest c-project/native-binding.json --out generated/c-project
```

The Rust target resolves arbitrary registry crates through Cargo, extracts the
resolved crate's public API through rustdoc JSON, and records the exact selected
version. It projects the representation-safe subset into Terlan declarations,
opaque types, native metadata, and a Rust adapter crate. Every callable that
cannot cross the boundary safely remains in `bindings/skipped-symbols.json`
with a stable reason; it is never silently omitted. Polars and Tokenizers use
this same path. Package-owned curated adapters may extend the generated safe
surface without adding crate-specific compiler dispatch.

The command-surface audit found no other binding target whose generic input was
secretly dispatched through a concrete package allowlist. TypeScript consumes
arbitrary declaration inputs, JS DOM consumes pinned manifests, and C/C++ both
consume normalized package metadata. The generic Rust projection is exercised
with package-neutral synthetic rustdoc graphs and the real Tokenizers crate.

Framework packages own declaration manifests, version selection, convenience
APIs, and compatibility policy. The compiler accepts any package through the
generic TypeScript target; it does not add framework APIs to generated output.
Manifest mode accepts multiple pinned inputs and preserves each input namespace.
Set `emit_interfaces` to `false` in that manifest to omit `.terli` sidecars.
The generated `.terl` sources still expose the public declarations, and the
binding manifest records a null `interface` for each module in this mode.

The direct TypeScript target pins a local declaration file and emits getters,
setters for supported writable properties, and `construct` for complete data
interfaces. Generated operations preserve the original JavaScript keys, including
reserved words and uppercase names. Optional fields accept `Option` values;
`None` writes `undefined` for optional/undefined fields and `null` for required
nullable fields. Generic payload identity is preserved. Readonly properties have
no setter. Constructors are withheld for inherited, constrained, partial, or
unsupported records; literal types keep read access without a widened write API.
Colliding helper names receive a stable numeric suffix. The generated manifest
records every operation and drives JavaScript emission without application glue.

The declaration target follows relative `.d.ts` imports, declaration equivalents
of `.ts`/`.js` specifiers, and directory indexes inside the input root. Named,
default and namespace imports and named/star re-exports retain the defining
type's identity. Referenced files are hashed into the generated input manifest;
reusing that manifest validates the transitive inputs as well as entry files.
Inline `import("./module").Type` references use the same export resolution.
The importer provides the scope for explicit type arguments. Required callable
properties declared with `typeof` can use signatures from local or imported
functions, including overloads. Those signatures resolve in their source file.
Class instance members and inherited interface/class members are exposed through
public aliases. Unconstrained generic methods and callbacks retain their type
parameters, with renaming to prevent inherited method parameters from capturing
receiver arguments. Private/protected class members are excluded.

Generic defaults are resolved at reference sites, including imported aliases,
base types and nested signatures. A default can reference earlier type parameters.
Missing, cyclic or unsupported defaults produce a skip when the caller omits
the corresponding argument. If an optional trailing method parameter has an
unsupported shape or refers to an unavailable type, the generator keeps the
callable prefix and marks it as partial in the manifest. The skipped portion
still counts against completeness.

A named finite union of JavaScript string literals exposes a typed value
constructor for each declared string. Re-exports expose those same
constructors. Matching inline unions use the same type, including
properties whose exact type is named by a TypeScript indexed access.
The constructors and `as_string` preserve the raw JavaScript string.
An anonymous string literal property can expose its own generated type under
the binding namespace's `literals` module. Equivalent sets of values share a
host type. Optional and nullable properties retain their absence contract.

An inline host record can retain raw `null` and `undefined` when its required
fields cross the JavaScript boundary unchanged. Keys outside Terlan's record
field syntax use generated accessors with the exact original key. A readonly
mapped record with no keys uses a generated opaque object type whose
constructor creates an empty JavaScript object.

Instance index signatures on interfaces and classes generate typed receiver
operations for string, number, and symbol keys. The JavaScript backend uses
bracket access, which preserves proxy traps and symbol identity. Reads include
raw `undefined` for missing keys, and readonly indexes expose a getter.
Declared `Record<string, V>` aliases expose those same string index operations.
The value type can retain JavaScript nullish values and checked function
signatures. Interfaces extending a string record inherit its index signature.
Closed object aliases composed of string dictionaries use native JavaScript
objects. Generated constructors omit absent optional fields, and string records
can use those object aliases as their value type.
Named record unions with a shared literal discriminant keep their type
parameters and expose constructors for each declared branch. The constructors
set the exact discriminant, omit absent fields, and exclude fields declared
as `never`. An optional discriminant has a constructor that leaves it absent.
Raw nullable fields retain `null` or `undefined` in those constructors. A
finite string field has a checked literal type. A union with one broad string
case can expose a constructor for that case alongside its literal cases.
Getters read fields declared in every branch and retain their combined types.
Generated `as_…` operations return an `Option` containing the original record
through a typed view of the selected branch. A tag shared with a broad string
case requires checks on the selected record's remaining fields. Those checks
cover literal values, primitives, nullish values, and supported record shapes.
Public aliases expose their views as nested modules.
Unions of named records and record unions expose getters for fields common to
every branch. A required field with disjoint literal values generates a
narrowing operation that returns the existing named arm, including its type
arguments. Public aliases retain the same getters and narrowing operations.
Mixed unions can include object records with required fields when the field
names and values have an unchanged JavaScript representation. Generated
signatures retain the record alongside the other union arms.
Unions of fixed callbacks retain their separate signatures. Callback types can
represent optional arguments as raw `undefined` alternatives. Standalone named
callbacks with optional arguments accept Terlan functions directly when their
signature already uses JavaScript representations. Their generated `call`
operation still accepts `Option` arguments and passes `None` as JavaScript
`undefined`.
An explicit method specialization can retain a factory that returns a checked
callback or a JavaScript record with required fields. The resolver simplifies
mixed intersections only when it proves that the retained type satisfies each
constituent. A variadic factory preserves a union result when every arm has a
checked JavaScript representation. A factory that returns another variadic
function also preserves that function's argument domain and result type.
Function-valued record fields retain their signatures.
A method bound of `Record<string, unknown>` retains its type parameter and
checks it with `std.js.Record.StringKeyed`. Structural records, visible Terlan
structs, and `std.js.Record` values supply string-keyed record evidence. A
factory can supply that evidence through its checked result type.

The declaration graph resolves unshadowed DOM names through the bundled browser
bindings, including qualified names in browser namespaces. It reads
property-only browser dictionaries from the pinned
declaration library for inheritance and structural type operations. Generated
bindings preserve the finite string aliases referenced by those fields.
Closed readonly mapped tables expose property getters and keep any intersected
call signatures. A call declared with a leading string literal binds that
argument, and readonly result tables expose their own typed getters or index.
Readonly object properties can expose receiver methods from local or imported
`typeof` function declarations. A readonly string-index binding with checked
host values also exposes `from_entries`, which preserves native nullish values
and callback identity. A record alias keyed entirely by private module-local
unique symbols can travel as an opaque host value when each variant requires
at least one symbol. Its constructors and symbol-keyed operations stay with
the JavaScript module that owns the symbols.
Callable bindings preserve readonly rest arrays of recursive host values.
If an optional union includes an unavailable type, the generated call can keep
the available alternatives and reports the narrower parameter as partial.
Mapped records evaluate finite key remapping, including template names and
conditional key filtering. When an intersection has additional optional
key domains, only fields proved disjoint from those domains are emitted.
Index signatures with a single string substitution expose typed operations
that accept the variable part of the key and preserve its literal prefix and
suffix. A concrete optional record can expose the same index operations when
other intersection parts are proved disjoint from that key domain.
Concrete aliases that satisfy the TypeScript bounds can construct one-field
objects using the exact JavaScript keys and value types.
When a closed alias maps the keys of a browser interface, inherited properties
from the pinned DOM declarations can supply additional typed getters and
constructors. A getter supplies the read type for an accessor pair, and a
field's type must agree wherever the mapped intersection mentions that key.
Equivalent unions can agree even when their alternatives appear in different
orders. Call-signature checks can inspect generic browser inheritance. Field
types still require a separate projection.
The getter distinguishes an absent optional property from a native `null`.
Numeric literal arguments, results, and mapped property values use generated
singleton types. Equivalent source spellings share a type and an exact `value()`
constructor. `as_number()` exposes the same JavaScript number for consumers
that need the wider `JsNumber` type.
Record constructors can accept named inputs that already have a JavaScript
representation. Re-exports preserve those constructors and their partial
status when an optional source field remains unsupported.
Ambient `Map`, `ReadonlyMap`, and `Set` references reuse the standard
JavaScript binding types with their declared type arguments. Interfaces with
call or construct signatures and supported function
and constructor aliases expose `call` and `new` with the original optional
arguments and rest arrays. Required closed-field method constraints become
Terlan structural implications. The typechecker verifies them at call sites.
Indexing a one-method object literal by its declared method name extracts a
fixed callback signature. TypeScript conditional checks retain method
bivariance, while the generated Terlan callback checks calls against its
declared parameter and result types. Callback arguments and results retain
raw JavaScript `null` and `undefined` when declared. A host
operation returning a nullable, parameterless cleanup callback exposes an
`Option` of a function that returns Terlan `Unit` after running the callback.
The binding manifest identifies transparent function aliases so coverage can
count calls through the type. The JavaScript backend normalizes checked
`Unit` callback results after the call. Remaining `Option` results that
require conversion appear in the binding manifest.
A concrete application must satisfy the alias bounds before generation. Open
bounded method aliases remain skipped.
Concrete browser bounds can use inheritance recorded in the pinned TypeScript
DOM declarations. Record-variant constructors accept fixed callbacks whose
parameter and result types preserve their JavaScript representation. A generic
host argument of `undefined` uses the opaque `std.js.Undefined` type.
Concrete method queries also generate record-variant constructors. Reduced
records can retain a named alias when the declared field types match exactly.
An alias of a method owner also exposes its generated option constructors
under the alias path. Both paths denote the same checked parameter type.
Closed recursive unions can expose checked constructors for JavaScript values.
Their opaque result preserves nested arrays, callbacks, and nullish values in
the host representation. TypeScript `bigint` maps to the opaque
`std.js.BigInt` primitive.
Known string keys can specialize a method whose `keyof` constraint and
indexed return refer to the same object. Each generated method passes the
original key as a JavaScript string and returns the field's declared type.
Inherited intersections and concrete generic aliases can contribute known
fields. A specialized alias keeps the other members of its generic target.
The general dependent signature remains visible as incomplete coverage.
For closed property shapes, the graph evaluates `Pick`, `Omit`, indexed
field reads, and `NonNullable` when the input is known. Finite string-keyed
`Record`, `Partial`, and mapped indexed copies can supply fields to those
computations. A mapped copy over `keyof` preserves optional properties.
An interface that extends `Partial<Base<T>>` inherits optional fields with the
original type arguments. Fields redeclared by the interface retain their own
optionality.
Filtering to string keys creates required fields whose values may be
`undefined`. Computed records require checked JavaScript object construction
before they can appear in generated runtime operations.
`Pick` with literal keys can also resolve individual fields through browser
interface inheritance and template-key records. An alias of the form
`T & Pick<T, Keys>` can generate a constructor for the selected keys when
`T` is a concrete mapped record with entirely optional properties. The
constructor's result remains assignable to `T`.
Record intersections retain distinct union branches, including optional
fields declared as `never`. Required record-union method arguments can use
generated constructors for branches with supported field types. Constructors
preserve JavaScript property names and omit absent optional fields. Required
fields need a checked value type. The compiler can project a constrained
method to its declared default when that default equals the bound. Projected
operations are reported as partial.
Named intersections of `object` and closed property records retain a reference
to the generated record type. The constructor and supported getters use the
source JavaScript keys, including keys for optional void-returning callbacks.
Property-only interfaces also gain constructors when their inheritance graph
is known and every required field can be constructed. Constructors report
partial coverage when they can safely omit unsupported optional fields.
Both `readonly T[]` and unshadowed `ReadonlyArray<T>` project to the standard
JavaScript readonly array when the elements have a supported representation.
`std.js.Array.as_readonly` preserves the JavaScript array's identity and
exposes the readonly type to Terlan callers.

The declaration graph specializes a conditional alias when it can prove its
test. It composes template literals from known string alternatives and can
match a concrete string against a template, binding its string `infer`
variables in the true branch. Recursive aliases can specialize while each
recursive call reduces the first concrete string, tuple, or record argument.
The evaluator follows transparent aliases for this measure and recognizes
`never` as a recursion base input. An inferred parameter in a unary `void`
callback can combine known parameter candidates as an intersection.
Conditional patterns with a `never[]` rest parameter can infer results from
known callable signatures. The graph evaluates `Awaited` through known
`Promise` and `PromiseLike` wrappers, and tuple patterns can have fixed
elements on both sides of a rest element.
Type predicates retain the narrowed type and its parameter position for
conditional inference. The graph checks the predicate's input domain before
inferring its result. Standalone predicate signatures still need a Terlan
binding that carries their narrowing contract.
Named primitive intersections with required readonly `unique symbol` fields
generate opaque types. Their generated `as_string`, `as_number`, or `as_bool`
operation returns the underlying JavaScript value. Re-exports and computed
aliases retain the original brand identity.
Concrete aliases of required-field records and fixed tuples can generate a
constructor for nested shapes containing exact literals. Generated JavaScript
supplies the literal fields and takes the remaining supported values as typed
inputs. Readonly tuples retain their declared slots and order.
Computed interface properties can use string literals from local ambient
constants or relative named imports and re-exports. Generated operations use
the resolved JavaScript property name. Within supported writable records,
setters can accept values of a declared opaque object type.
For known object, tuple, and array shapes, the graph can infer fields and
elements through conditional patterns. It checks capture constraints, keeps
optional and required fields distinct, and retains readonly tuples when
checking assignability. Mapped types over finite string keys specialize the
value separately for each key and preserve optionality for direct `keyof`
copies. Named object aliases with method signatures can compose `Pick` and
`Omit` projections of known string keys. A projected method keeps the source
type for a polymorphic `this` return. Overlapping member contracts remain
explicit coverage gaps. In type computations, a string-indexed record supports
key lookup and is checked against another string-indexed record by its value type.
The graph evaluates `Extract` and `Exclude` when it can prove the
assignability of each union member. It also evaluates intersections of known
string keys and mapped types over a uniform string index.
A closed `Partial` of a method-bearing interface can expose a constructor with
optional properties and typed callbacks. Callbacks can ignore an optional
suffix of the JavaScript argument list. The manifest records partial coverage
when the constructor omits arguments or unsupported fields. A string-keyed
record of these values retains the generated value type.
`NonNullable` retains a resolved interface or instance type when removing
`null` and `undefined` from an indexed value.
It resolves `ConstructorParameters` and `InstanceType` for known
constructor signatures, and uses fixed argument tuples to specialize callback
signatures derived from constructors. The graph evaluates
`ReturnType<typeof receiver.method<...>>` from a local annotated ambient
`const` when exactly one overload accepts the supplied number of type
arguments. It checks the type arguments against their declaration bounds,
including inherited structural interfaces and readonly arrays of them. A
type alias for that method instantiation can expose `invoke` with an explicit
receiver, optional arguments and the checked result type. A required
`never` argument rules out invocation. A computed record in the receiver or
result uses its matching named alias as an opaque type.
A constrained method with one required input and an opaque generic result
can expose a direct call. For named literal shapes in the explicit declaration
inputs, the generator checks the method against concrete receiver types and
records the accepted applications in the manifest. This also covers receiver
types produced by checked calls on nongeneric receivers. The generator
preserves a named computed result when available and assigns an opaque name
to an anonymous computed record. Terlan uses the manifest to infer the result
and checks the receiver and input at the call site.
The generator also handles a constrained type parameter that appears as the
sole argument of an opaque result type. The caller supplies that parameter
as a type argument, and the generated overload preserves its runtime
arguments and optional parameters. The generator checks candidate type
arguments against the TypeScript constraint and preserves the identity of the
named binding types it admits.
Constrained aliases also specialize only when the supplied arguments satisfy
their bounds. Named unions distribute
through naked type parameters. Fixed
positional tuples use Terlan tuple types. Named variadic tuples with a single
homogeneous array segment can expose a typed `pack` operation that preserves
the order of the fixed slots and the identity of their values. A homogeneous
rest signature checks each fixed callback parameter contravariantly and the
return type covariantly. Conditional tuple patterns can match an annotated
callback at the end of a tuple and evaluate its awaited result. A rest-only
callable constraint with an unrestricted parameter domain and result becomes
checked callable evidence on the pack operation and its re-exports.
Rest-only callable and constructable value types use opaque JavaScript
references. Their type arguments retain the any-rest and never-rest domains.
An `unknown[]` rest signature retains its own domain. Use
`std.js.Callable.from_rest_function` to collect the positional arguments into
an array of `Unknown` values.
References with a supported result also carry its declared type. The
`std.js.Callable.from_nullary_function` bridge preserves the result type of a
checked parameterless callback when passing it to a never-rest signature.
For functions returning a value or `undefined`, `UndefinedOr` retains that
result alternative. A checked callback can return a value or
`std.js.Undefined.value()` directly.
Generated `call` operations spread a native array into the JavaScript
argument list. A typed rest signature keeps its array element type. An `any[]`
or `unknown[]` rest signature accepts a native array with an inferred element
type and preserves the declared result. An alias projected to a never-rest
callable exposes a call with no positional arguments.
When a named call or construct signature participates in a conditional alias,
the declaration graph can specialize its shape before choosing the reference.
The TypeScript `object` keyword maps to the opaque JavaScript object type,
including when it fills in a generic argument's default. A generated manifest
records declared object types so that a named binding can satisfy an object
bound without changing its field types.

Unresolved imports and aliases never become `Dynamic`. Generated manifests carry
`coverage.complete` and `coverage.skipped_declarations`, and the declaration CLI
warns when generation is partial. Unresolved conditional tests, unsupported
type operators, callable/index
signatures, generic constraints outside the supported shape subset,
constructor-side class APIs, and non-relative package resolution remain explicit gaps in the
skipped manifest. A generated module count is not evidence of complete package
coverage.

The manifest-backed C++ generator is the first general C++ package path.
It reads normalized symbol metadata from maintained C++ tooling using schema
`terlan.cpp.binding.v1` and package mapping policy schema
`terlan.cpp.mapping.v1`, then writes Terlan source modules, NativeBoundary
metadata, generated docs, a skipped-symbol snapshot, and a real Rust/C++
adapter under `native/rust`. Metadata records the producing frontend, target
triple, C++ language standard, and one-based declaration source locations.
Compile provenance also records package-relative include roots, preprocessor
defines, and the exact tokenized frontend arguments. Every declaration records
documentation, export annotations, stable overload-set identity, and
structured types containing declared/canonical spelling, constness, pointer
depth, reference kind, function-pointer status, and template dependence.
Parameters additionally preserve input/output direction and defaults.
Extracted symbols contain declaration facts only. The package-owned mapping
section supplies a unique bind/reject disposition for every symbol, opaque
resource ownership and thread-safety assertions, and reviewed rejection
families. Missing, duplicate, unknown, or metadata-leaking policy entries fail
before an output directory is created.
Homogeneous C++ declarations may use `function_families` and mapping
`symbol_families`. Shared public shape and reviewed policy are written once;
each member needs only its exact extracted symbol ID unless its public name or
documentation differs. The generator expands both shorthands into ordinary
per-function and per-symbol records before the existing validation pipeline,
and the normalized generated manifest retains that explicit expanded evidence.
Generated modules may declare `type_imports` for opaque or copied types owned by
a sibling module. Imports must resolve uniquely inside the same manifest and
cannot name the importing module; emitted Terlan uses ordinary selected imports while the
native helper retains one canonical resource identity and handle table for the
whole package.
The binding manifest separately owns a structured adapter build plan. It
declares generated-adapter include roots, preprocessor definitions, library
search paths, typed static/dynamic/framework links, target OS/architecture/
environment conditions, and rebuild inputs. Paths must remain below the
generated adapter root, target selectors and library names use restricted
alphabets, duplicate conditions are rejected, and newlines are forbidden in
Cargo directive values. The generator translates this data directly into
`cxx_build::Build` calls and Cargo directives; it never constructs a shell
command.
The adapter contains a generated `cxx::bridge`, a `cxx-build` build script,
copied declared C++ inputs, and executable Terlan consumer tests. Its helper
stores all package resource types in one generated tagged enum, validates both
wire and stored type identities before access, and dispatches each operation
to its declared `UniquePtr` type. Every resource requires at least one reviewed
producer anywhere in the package and exactly one disposer in its owning module.
The generated `terlan.toml` records the public package namespace, library
artifact kind, and `[native.rust]` helper contract. Git package resolution
therefore carries the helper's package directory and isolated native target
directory into normal build metadata. `terlc run` can build the C++ adapter
from the immutable package cache and install its helper environment without a
compiler-checkout path or a manually supplied helper variable.

Opaque C++ records may be returned by value. The generator emits a catch-all
`noexcept` C++ adapter that moves the value into `std::unique_ptr`, declares it
in the generated `cxx::bridge`, and routes the helper through that generated
function. Free factories and immutable resource methods use the same rule.
Flat structural returns whose exact C++ type is `std::tuple<Resource, ...>`
use a generated opaque carrier. The carrier independently owns every moved
tuple element, generated take functions transfer each element through CXX, and
the helper publishes the ordered Terlan handle tuple only after every element
has been recovered successfully.
When a selected declaration belongs to an overload set, the adapter emits an
exact typed `static_cast` and supplies omitted reviewed trailing defaults, so
package authors do not write overload-disambiguation shims. Integer
`ArrayRef`-style parameters lower from a CXX integer slice
by constructing the call-scoped upstream view from `(data, size)`. Optional
integer ArrayRefs use the same bridge-safe slice and are constructed inside the
generated C++ call. Trailing
parameters with extracted C++ defaults may be omitted from the public Terlan
operation. Cross-namespace opaque records receive per-type CXX namespace
annotations.
Public function arguments may independently declare Terlan defaults. The
generator accepts only validated finite `Int`, `Float`, `Bool`, JSON string, or
`List[Int]` literals and requires every defaulted parameter to be trailing. It
emits the default on the original public function, so package authors do not
create separate convenience aliases or handwritten forwarding wrappers.
Exact overload calls normalize Clang's declaration-oriented braced-default
spelling before placing it in a call expression.
ATen/c10 `Scalar` inputs lower from public `Int` or `Float` arguments inside
the same generated adapter, preserving the exact extracted overload signature.
A public `value_is_int: Bool, value_int: Int, value_float: Float` triple may
also map to one extracted `Scalar` parameter. Generated C++ selects and
constructs the exact integer or floating Scalar without a package-authored
tag-dispatch wrapper.
Reviewed finite enums can lower into `std::optional<CppEnum>` parameters: the
bridge transports an integer privately, and generated C++ constructs the exact
optional enum type. Omitting a trailing optional still uses its extracted C++
default, so package authors need no optional-value shim.
Reviewed public overloads may also omit an extracted required
`std::optional<T>` parameter. The generated exact call supplies
`std::nullopt` at that position, including between mapped parameters, rather
than requiring an author-written forwarding overload.
Primitive `std::optional<T>` inputs also recognize the conventional adjacent
public pair `has_<parameter>: Bool, <parameter>: T`. Generated CXX transports
both scalars and constructs either the exact optional value or `std::nullopt`;
the convention composes with free, owned-result, and mutable-output adapters.
Copied C++ value records declared as `string_value` lower from public Terlan
`String` arguments by constructing the exact value inside generated C++,
including `std::optional<Value>` parameters. A reviewed `string_projection`
pairs an extracted resource getter with an extracted zero-argument
`std::string` method; the generator contains both calls and copies the result
back to Terlan without an author-written value or ABI wrapper.
Plain extracted `std::string_view`/`c10::string_view` inputs lower from public
`String` through generated `rust::Str` parameters and call-scoped upstream
views. A required public `String` can likewise supply a present extracted
`std::optional<string_view>` parameter; generated C++ constructs both the
call-scoped view and its optional wrapper, so package authors do not write a
string-view conversion shim.
Concrete function-template arguments remain extractor-owned metadata and are
rendered into generated contained calls, allowing an exact specialization such
as `Scalar::to<long>()` without an author-written dispatch wrapper.

Build plans may declare environment-rooted external C++ SDKs with relative
include roots, library search paths, typed linked libraries, and rebuild
inputs. Generated packages therefore resolve binary distributions such as
LibTorch at build time without copying them or embedding a machine-local path.
Cargo watches the declared SDK include directories, library search directories
and additional rebuild inputs. Changing the SDK root or compiler search path
environment also triggers a rebuild. Cargo uses file timestamps, so a separate
content-addressed helper cache must still fingerprint SDK contents and search
order before reusing a binary.

The same manifest can map extractor-owned C++ record fields into ordinary
copied Terlan structs. A `value_projection` operation names one reviewed
zero-argument getter per field; the helper copies those primitive results into
the `ok_record` protocol, and the VM reconstructs `ReplValue::Record` rather
than allocating a native handle. Each copied struct receives an exported
snake-case constructor so external modules do not bypass Terlan's struct
construction boundary. A function argument may declare `fields` that map each
reviewed record field to the next named scalar C++ parameter. Generation
requires a complete, unique, ordered, type-compatible mapping and the helper
checks the record identity and every `Int`, `Float`, or `Bool` field before
entering C++. An `owned_value_projection` supports a reviewed free function
returning `std::unique_ptr<Record>`. The generated helper checks the temporary
for null, invokes one complete reviewed primitive getter set, emits the
ordinary record, and drops the temporary without allocating a handle. The
returned record may be declared by another module in the same generated
package.
The executable copied-result surface also
maps owned `std::string`, `std::vector<std::uint8_t>`, and
`std::vector<std::int64_t>`, and `std::vector<double>` values into ordinary
`String`, `Bytes`, `List[Int]`, and `List[Float]` values. These C++ results must
use `std::unique_ptr`; the helper
rejects null results, copies their contents into the response protocol, and
drops the native container before returning control to Terlan.
An `int_list_projection` handles borrowed `IntArrayRef`-style getter results:
generated C++ copies the view into `std::vector<std::int64_t>` before the
getter's owner can change, and CXX then carries that owned vector through the
existing `List[Int]` result path. Inherited getters require Clang-proven public
base conversion just like enum and integer projections.
A `resource_list_projection` selects a const method returning
`std::vector<Resource>` and exposes `List[Resource]` without an author-written
wrapper. The selected callable may also be a free function, including one that
simultaneously consumes a generated resource-list collector. Generated C++
owns the vector, contains reviewed exceptions, and
copies each element into a `std::unique_ptr<Resource>`. The generated helper
collects all non-null values before allocating any public handle, so a failed
element copy cannot publish a partial list. Reviewed trailing C++ defaults may
be omitted from the public function exactly as for owned-value adapters.
Public `List[Resource]` inputs map to extracted immutable
`ArrayRef<Resource>` and `IListRef<Resource>` parameters. The VM transports a
typed handle list; the helper validates every owner, type, and generation and
copies each C++ value into one generated collector. That collector alone
crosses `cxx`, and generated C++ supplies its owned vector to the upstream
call. Empty and repeated lists are supported, no handle-table borrow escapes
the call, and package authors write neither a collector nor a list shim.
When an existing public contract separates the first required resource from a
possibly empty remainder list, the list argument may declare
`prepend_resource: true`. The generator validates an immediately preceding
matching opaque resource, copies it into the same collector before the list
elements, and still exposes exactly one `ArrayRef<Resource>` or
`IListRef<Resource>` parameter to C++. This preserves nonempty public contracts
without a package-authored forwarding wrapper.
Copied `Bytes`, `List[Int]`, and `List[Float]` arguments lower to
`rust::Slice<const std::uint8_t>`, `rust::Slice<const std::int64_t>`, and
`rust::Slice<const double>` respectively. These slices remain borrowed only
for the duration of the C++ call. Primitive `Float` and `Bool` arguments and
results use explicit protocol variants. Methods and free
functions may return any package-owned opaque resource, including a resource
declared by another generated module; the helper resolves the canonical owner,
stores the returned `UniquePtr` in that owner's handle variant, and preserves
one type identity across module boundaries. Such an operation satisfies the
returned resource's producer requirement without requiring an artificial
same-module constructor.

An immutable method or free function may also accept a reviewed package-owned
opaque resource through a `const T&` C++ parameter. The public argument names
the resource type, CXX receives `&T`, and the helper independently validates
the secondary handle's owner, type, and generation before borrowing it only
for that call. Passing the receiver itself is valid for immutable operations.
Mutable methods without generated containment cannot borrow another opaque
resource because that would make aliasing dependent on runtime handle identity;
generation rejects the shape with `cpp.lifetime.mutable_alias`. A reviewed
mutable free function or exception-contained mutable method can accept
secondary `const T&` resources: the helper validates and copies them through a
generated CXX value adapter before borrowing the target, including when an
input handle equals the output handle. A contained method whose C++ receiver is
`const` may still declare public mutation when its extracted result is a mutable
receiver alias; the adapter strengthens only its generated receiver parameter
to preserve CXX `Pin<&mut T>` and handle-table exclusivity.
Mutable free functions may retain more than one package resource when every
additional output is explicitly marked mutable and maps to an exact non-const
C++ reference. The helper validates distinct output handle IDs, copies all
read-only inputs first, temporarily removes every output from the handle table,
passes simultaneous `Pin<&mut T>` values through generated CXX, and reinserts
all outputs before decoding success or failure. Exact tuples of output aliases
may be discarded for public `Unit` results.

Selected C++ enums become finite Terlan atom unions. Maintained Clang metadata
retains named enumerators and exact discriminants for provenance, while package
policy assigns public variant names and stable atoms. A generated C++ adapter
compares named enumerators and returns only the reviewed atom string. Enum
arguments take the inverse path: the helper accepts a finite atom, rejects
unselected values, and lowers the atom to its extractor-recorded integer only
at the package-owned C++ wrapper call. C++ discriminants therefore remain
private to the adapter rather than becoming public Terlan integer codes.
The generated public union is written directly in terms of atom literals, with
named singleton aliases retained for ergonomics, so native calls transport the
enum as a scalar rather than an actor-owned managed allocation. Enum getters
declared on an extracted base class may be projected from an opaque derived
resource when Clang metadata proves the inheritance relation.
Throwing zero-argument primitive getters use `scalar_projection` to reuse the
same generated containment envelope while exposing an ordinary public `Int`,
`Float`, or `Bool`. This permits inherited metadata such as rank,
element-count, or device predicates only
when Clang proves the concrete resource's public derived-to-base conversion.
Trailing C++ parameters may remain absent from the public Terlan signature
when every omitted parameter has an extracted default; the generated adapter
invokes the method without those arguments and lets the C++ declaration own
their exact semantics.

Selected throwing C++ methods require an explicit package-owned exception
policy. The policy defines a stable lowercase error code and public one-line
message. A generated `noexcept` C++ adapter catches every exception before it
can cross `cxx`, suppresses upstream exception payloads, and returns an opaque
success/error envelope. The helper decodes that envelope into
`Result[T, std.core.Error.Error]`; failure to allocate an envelope remains a
separate native transport error. Throwing symbols without this complete policy
are rejected before generation.

Unsupported pointers, unreviewed borrowed lifetimes, templates, uncontained exception
crossings, overloads, callbacks, variadics, inheritance, unknown ownership,
and unmapped types receive stable `cpp.*` rejection families and are never
emitted as partial bindings.

The checked `cpp_native_boundary` fixture is package-neutral and models the
curated-wrapper approach used by Python extension projects. Real packages are
external consumers of this generator. PyTorch bindings live in the separate
`terlan-pytorch` Git repository, not in the compiler.

The manifest-backed C ABI generator consumes schema
`terlan.c-abi.binding.v1` with normalized declaration metadata schema
`terlan.c.metadata.v1`. It writes raw Rust `extern "C"` declarations, a safe
owned-handle adapter, NativeBoundary metadata, stable skipped-symbol output,
and an executable Terlan consumer. Bundled inputs use a `cc` build script;
external distributions instead declare a root environment variable, library
search paths, dynamic libraries, and runtime search paths. Normalized C aliases
are resolved before Rust FFI emission, including aliases for status values and
opaque pointer handles. Generated adapter crates opt out of enclosing Cargo
workspaces so package repositories remain independently buildable. Producers
identify metadata as either normalized Clang LibTooling output or a reviewed,
curated declaration snapshot; curated inputs cannot claim the Clang format.
Declared `.c` sources compile as C11 while `.cc`, `.cpp`, and `.cxx` adapters
compile separately as C++17, allowing a package to contain its C++ API behind a
metadata-described C ABI without teaching the compiler about that library.
Packages may also declare one package-owned Rust extension source with exact
stable dependency versions. The generator copies and re-exports that source so
reviewed unsafe integration details remain inside the generated NativeBoundary
crate instead of leaking into the safe VM runtime.
Direct borrowed `const char *` inputs map from Terlan `String` through a
call-scoped `CString`; interior NUL bytes are rejected before native execution.
Each manifest-declared opaque C resource receives its own generated Rust owner,
producer validation, and exactly one typed destructor. The native helper stores
all such owners in a tagged enum and checks wire identity, stored identity, and
generation before a call-scoped borrow. Immutable operations may therefore
borrow one opaque resource as receiver and another as an argument, returning
any declared owned resource without exposing or confusing their C pointers.
Pointers are admitted only when metadata supplies direction and ownership;
borrowed integer arrays additionally require an opaque owner, a reviewed
length-symbol reference, and an immediate-copy policy. Generated Rust validates
the length and copies the array into owned memory before the owner borrow ends.
Reviewed dispatcher bindings describe every StableIValue stack slot explicitly.
Required opaque handles use owned duplicated handles; present optional handles
use `owned_optional_handle_copy`, which allocates validated StableIValue backing
storage before transferring any nested handle ownership. Integer optionals use
the same allocator/destructor contract. Owned integer lists use separately
validated allocate/push/delete symbols, populate elements under an armed cleanup
guard, and transfer the finished list into the dispatcher stack. This lowering
is schema-generic and contains no package or operator names. Fixed schema string
values use `owned_string_literal` with separately validated allocate/delete
symbols; generated Rust copies the metadata bytes under an armed guard and
transfers the owned string only when the complete stack is dispatched.
Other borrowed results, missing destructors, callbacks, variadics, unsupported unions,
unversioned ABI structures, and thread-local errors are rejected. The checked
compiler fixture remains package-neutral; PyTorch-specific metadata and its
ABI-contract fixture are owned by `terlan-pytorch`.

The Rust implementation generates the curated Polars package skeleton only. It
writes deterministic templates for the manifest, Terlan DataFrame module,
`.typi` interface summary, Rust crate mapping metadata, native ABI metadata,
Rust adapter `Cargo.toml`, and Rust adapter ABI stub with local smoke tests. It
does not inspect the upstream crate or produce broad bindings yet.

The TypeScript DOM implementation reads a pinned input manifest, validates
committed `.d.ts` hashes, parses declarations through Oxc, maps supported
interfaces into `std.js.Dom.*` module plans, and writes deterministic `.terl`,
`.typi`, and generated binding manifest files. It does not use npm
resolution, Node package lookup, or the network during normal generation.

Generated TypeScript bindings can use package namespaces as well as `std.js`.
Select their metadata when compiling a consumer:

```sh
TERLAN_JS_BINDING_MANIFESTS=generated/std-js/std/js/manifests/std_js_bindings.json \
  terlc build app --target js.browser
```

The variable accepts an operating-system path list. The compiler loads each
manifest's callable contracts and adjacent generated summaries, then emits host
property and method operations using the original TypeScript names. Fixed-arity
callback parameters retain their Terlan function types. Generic, optional, and
variadic callback parameters carry explicit skipped-shape diagnostics.

In the declaration graph, fixed-arity callbacks with an explicit TypeScript
`this` parameter retain that receiver type. The generated `from_function` takes
a Terlan function whose first argument is the receiver. `call_with_receiver`
invokes a JavaScript callback with the supplied receiver and its ordinary
arguments. A TypeScript `void` callback expects Terlan `Unit` and returns native
JavaScript `undefined`.

The declaration graph follows relative imports referenced by namespace aliases.

## Boundaries

- Do not fetch Cargo metadata from the network.
- Do not inspect Rust crate sources.
- Do not parse C or C++ source in the compiler. Consume normalized metadata
  from maintained tooling and copy only explicitly declared build inputs.
- Keep generated `.deps` summaries synchronized with interface dependency hashes.
- Do not link the real `polars` crate until the DataFrame native smoke wrapper
  slice opens.
- Do not add real third-party native libraries to the compiler workspace;
  package repositories consume generated adapters externally.
- Do not silently approximate complex TypeScript unions; record a stable
  skipped-declaration reason instead.
- Do not resolve TypeScript packages dynamically during normal generation; use
  pinned manifests and committed input hashes.
