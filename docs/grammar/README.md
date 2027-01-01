# Terlan Grammar Notes

[TERLAN_SYNTAX_SPEC.ebnf](TERLAN_SYNTAX_SPEC.ebnf) describes the source
syntax. These notes explain contextual rules and give examples.

The self-hosted compiler uses a handwritten
[parser](../../compiler/frontend/src/frontend/parsing/Parser.terl).
For example, it reads a short constructor's signature and supplies the
declared owner as its result type. A signature followed by a period
uses the same [pattern clauses](../../compiler/frontend/src/frontend/parsing/FunctionClauses.terl)
as a function. Changing the EBNF alone does not change this compiler.

## Contract And Contextual Rules

`SyntaxSpec` consumes the complete input. `EOF` marks the end of the input
after any trailing whitespace and comments.

- A single underscore can separate digits in each part of a decimal
  literal. For example, `1_000.0_5e-0_1` is valid. Consecutive or trailing
  separators are errors.
- A comprehension starts with a generator: `[x | x <- xs, x > 0]`.
  `[head | tail]` is list construction. A filter cannot precede the first
  generator, and a comma-separated sequence of filters alone is invalid.
- Positional call arguments precede named arguments. `f(1, value = 2)` is valid;
  `f(value = 2, 1)` is rejected during lowering. The compact `CallArgList`
  production intentionally leaves this ordering to contextual validation.
- Module calls use dotted imported namespaces, such as `Console.println(value)`.
- A module constant can take its type from the initializer, as in
  `const FIELDS = Columns().` An annotation can supply type arguments
  that the initializer leaves open. Earlier constants are visible to
  later initializers in the same module. An unannotated uppercase name
  bound to a string literal still denotes that exact external value in
  type and expression positions.
- `TypeName`, `TypeVar`, `ConstName`, and `ConstructorAtom` name semantic roles
  of the same lexical `UpperIdent` class. Resolution determines their meaning.
- `AppliedTypeRef` denotes nominal type application. `TraitImplRef` additionally
  admits arguments such as `T => { name: String }` that bind structural evidence.
  It does not introduce a general type-parameter declaration list: arguments
  such as `const N: Int` are not accepted in an impl trait reference.
- Comparisons and casts associate to the left. `a < b < c` parses as
  `(a < b) < c`, not a Python-style comparison chain; ordinary type checking
  still applies. `value as Foo as Bar` likewise nests left to right.
- Comma and semicolon policies are production-specific. Value and pattern
  lists and call arguments permit trailing commas; type arguments, type
  parameters, and declaration-head constraints currently do not. Universal trailing
  commas would require a coordinated language change, not an EBNF-only edit.
- Callable parameters may name a trait directly, such as
  `(router: Router) filter(filter: RequestFilter): Router`. Each such
  parameter has its own implicit receiver type. Name that type when it
  also appears elsewhere in the signature, as in
  `keep[T: Show + Equal](value: T): T`. Declare type parameters and their
  bounds together in square brackets. Given `trait Strategy[M, State]`
  with receiver `M`, write `run[M: Strategy[State], State]`. Only the
  independent arguments appear in the bound, in declaration order.
  Functions, receiver methods, trait methods,
  implementations, interfaces and scripts all use the same syntax. Separate
  constraint lists and angle brackets in a callable head are syntax errors.
- Ordinary expression assignment targets indexed locations. Plain `x = y`
  is not general expression assignment; script bindings and named arguments
  have separate rules. `mut` receiver behavior is described under Methods.

The self-hosted [signature tests](../../compiler/frontend/tests/frontend/parsing/FunctionSignatureTest.terl)
check clause names and arity. The [initializer tests](../../compiler/frontend/tests/frontend/runtime/InitializerTest.terl)
exercise argument labels, pattern matching and result types through execution.
The Tree-sitter corpus checks editor trees separately.

## Shared Syntax Conformance Corpus

[`syntax_conformance.json`](fixtures/contract/syntax_conformance.json) maps each
named case to an EBNF production, expected compiler and editor outcomes,
and a compact syntax tree for accepted input. Contextual rejections can
also pin a diagnostic.
The source examples and exact editor trees live in
[`syntax_contract.txt`](../../tree-sitter-terlan/test/corpus/syntax_contract.txt).
Run `make syntax-contract-check` to test the editor and handwritten parser.
The editor supplies each example to a temporary Terlan test, which compares
the parsed tree with the expected shape or checks the first diagnostic code.
The generator checks that each production exists in the EBNF. The
`ebnf` field documents how the production reads. The generator requires
a `contextual` explanation wherever that reading differs from the compiler
expectation. For example, the argument list production permits a positional
argument after a named one. The handwritten parser rejects that ordering.

Tree-sitter checks every expected tree, including `ERROR` and `MISSING` nodes
for recovery cases. The manifest distinguishes editor recovery from ordinary
acceptance and requires a reason whenever editor and compiler acceptance differ.
The editor permits different named-argument ordering and type list trailing
commas. The `raw-spaced` example tests a record update. The editor
reads `markup {body}` as a raw block while the handwritten parser reads a
record update. These examples test syntax. Names and declared return types
need not form a well-typed program.

Run `make frontend-syntax-check` to test the handwritten lexer, syntax
tree, parser, annotation handling and formatter with the rebuilt compiler.
Run `npm run check:cli` in `tree-sitter-terlan` for the editor corpus.

Changes to accepted syntax or tree interpretation must update the relevant
production or contextual rule and its positive/negative examples in the same
change. Review editor tree updates before accepting them. Do not change an
expected rejection merely to make a parser regression pass. New editor gaps
require an explicit reason in the manifest. Renamed or missing rules, duplicate
case IDs, unlisted source cases, missing AST expectations, unexplained divergence,
and differences from the expected compiler or editor outcomes fail the gate.

The corpus covers selected syntax and recovery cases. It does not execute
the EBNF or establish equivalence across the whole language.

## String interpolation

In expression position, double-quoted strings support `${expression}`:

```terlan
println("Count: ${count}; next: ${count + 1}").
```

Each expression must satisfy `std.core.String.Show[T]`. Interpolation calls its
`to_string` implementation through the generic `std.core.String.show` helper.
Interpolation loads the standard `Show` trait; interpolating primitive values
does not require an explicit import.
Built-in instances cover `Int`, `Float`, `Bool`, `String`, and `Unit`; custom
types use ordinary `Show` implementations. Missing, denied, and ambiguous trait
evidence is checked by the ordinary trait machinery. Generic functions need the
same `Show[T]` bound as an explicit call to `show`.

Expressions and their conversions execute once, from left to right. The result
is a `String`. Expressions may contain nested strings, braces, and comments.
Use `\${name}` for the literal text `${name}`; ordinary `{braces}` remain text.
String patterns retain their existing `${binding: Type}` capture semantics.
HTML escaping and SQL parameterization remain responsibilities of their typed
HTML and SQL constructs, rather than string interpolation.

The EBNF string predicate checks balanced lexical islands. Expression validity
is a contextual constraint: empty or invalid expressions are compiler errors.
The editor retains strings as opaque tokens and does not typecheck their islands.

## Keyed Containers

Terlan uses one field language for anonymous keyed values, nominal keyed values,
and destructuring.

```terlan
{ name: "Ada", age: 42 }
User { name: "Ada", age: 42 }

case value {
  { name: name } -> name;
  User { name: name } -> name
}
```

The syntax model is:

- `{ key: value }` is an anonymous keyed container. It can represent a map,
  object, document, JSON object, or any other container with fields whose
  concrete meaning is supplied by type context and lowering.
- `Type { key: value }` is a nominal keyed container.
- `{ a, b }` is a positional tuple.
- `{}` is the empty anonymous keyed container.
- `:` is the field separator for construction and destructuring.
- `#{ ... }` is not canonical Terlan source syntax.

Formatter output should include a space before nominal keyed container braces:
`User { name: "Ada" }`, not `User{name: "Ada"}`.

## Documentation Comments

Public documentation uses declaration-leading block comments:

```terlan
/**
 * @param value input value
 * @returns transformed value
 */
pub transform(value: Int): Int ->
  value.
```

Documentation blocks describe public APIs for humans and documentation tooling.
They are separate from `@annotation` metadata, which is consumed by compiler
phases.

Document struct properties with a block immediately above each field. Describe
the field's purpose, units, valid values, or absence conventions where relevant.
The field declaration already provides its name and type:

```terlan
/** Failure returned while decoding a Registry publication request. */
pub struct RegistryProtocolError includes Error {
    /** JSON syntax error column, or zero for a policy failure. */
    offset: Int,
}.
```

Field documentation appears in generated API references. Read public fields
directly, such as `error.offset` and the included `error.code`; avoid accessor
functions or receiver methods that only return a public field. Use functions
for operations that compute, convert, or validate values.

Line comments beginning with `//` are implementation comments and are not public
documentation. The old `//!` and `///` public documentation forms are migration
debt and are not canonical Terlan source style.

## Annotations

Annotation values are typed compiler metadata, not runtime expressions.
Compiler-known annotation paths define schemas that are checked after parse:
required keys, optional keys, key spelling, value type, repeatability, and valid
declaration target.

Target profiles can inspect unknown annotation paths and reject them before lowering. Schemas should not force declarations
to repeat identity information already implied by module path, declaration name,
arity, receiver shape, or type signature.

Annotation schema validation is a compile-time gate. A declaration with missing
required keys, unknown keys, wrong value types, duplicate non-repeatable keys, or
an annotation/key applied to an invalid declaration kind is rejected before
semantic lowering, CoreIR, or backend emission.

`@pure` is compiler metadata for function and receiver-method declarations. It
is marker-only: source cannot pass trusted options or effect claims through
metadata. The compiler owns purity validation from the function body, and later
phases may use validated purity for guards, templates, native lowering, or
constant folding without changing runtime semantics.

## Visibility

Terlan source uses declaration-site visibility. A declaration is private to its
module unless marked `pub`.

- `pub` on a function exports the function by name and arity.
- `pub` on a type exports the type name and type-parameter arity.
- `pub` on an opaque type exports the type name and arity while hiding its
  representation.

Backend-specific export attributes are generated by backend emitters, not
accepted as Terlan source grammar.

## Type Alias Shorthand

A non-opaque source type alias without an explicit body is a singleton atom
alias. The compiler derives the atom name from the type name using snake case:

```terlan
pub type Hit.         // Atom["hit"]
pub type InvalidMove. // Atom["invalid_move"]
```

Public singleton atom aliases must have one declaration in the compilation's
module graph. Declaring the same atom again, including with a different name or
shorthand spelling, is a `duplicate_atom_alias` error. Import the shared alias
instead. References to a shared alias, atom values inside unions, private aliases,
and opaque types do not introduce another public singleton atom declaration.

Generated interface summaries may still use bodyless type headers to declare a
nominal public type without exposing a body.

## Opaque Types

An opaque type declaration defines a nominal type whose representation is known
inside the defining module and hidden outside it.

Inside the defining module, the opaque type may be constructed from and coerced
to its representation type. Outside the defining module, only the opaque type
name and arity are visible. External code may use values of the opaque type but
may not construct, deconstruct, or coerce them through the representation type
unless public functions expose that behavior.

The defining module can match an opaque tuple directly. A binding retains
each field's declared type, including type arguments and nested opaque types.
A client must use the public operations even if it declares an identical tuple.

```terlan
module geometry.Pair.

pub opaque type Pair = {Int, Int}.

pub sum(pair: Pair): Int ->
    let {left, right} = pair;
    left + right.
```

A constructor with the same name as an opaque type owns calls to that name.
Inside its own body a one-argument call wraps the representation. Other
functions in the defining module call the declared constructor, even when
the argument count differs. An arity error cannot bypass validation.

When two factories need to wrap independently, give both factories distinct
names and leave the type name available for wrapping inside the module.

```terlan
import std.core.Result.{Err, Ok, Result}.

module measures.Weight.

pub opaque type Weight = Int.

pub type Failure: Int = NEGATIVE = 1.

pub from_total(n: Int): Result[Weight, Failure] ->
    if {
        n < 0 -> Err(Failure.NEGATIVE);
        _ -> Ok(Weight(n))
    }.

pub from_net(gross: Int, tare: Int): Result[Weight, Failure] ->
    if {
        tare < 0 or gross < tare -> Err(Failure.NEGATIVE);
        _ -> Ok(Weight(gross - tare))
    }.
```

## Module interfaces

Declare a public contract in the module's `.terl` source. The compiler derives
the interface from its public declarations. For example, save this module as
`src/ledger/Money.terl`.

```terlan
module ledger.Money.

pub struct Money {
    pence: Int,
}.

pub (value: Money) amount(): Int ->
    value.pence.
```

Check the source tree, write an interface bundle, then verify the bundle
against the source.

```sh
terlc check src
terlc interface src/ledger/Money.terl --out-dir build/interfaces
terlc interface --check src/ledger/Money.terl --out-dir build/interfaces
```

The generated file is `build/interfaces/interfaces.typi`. A missing or
stale entry fails verification. Update the source and regenerate the bundle
when its public contract changes. Use an opaque type when callers must go
through a constructor to establish an invariant.

### Explicit constructors

Use `->` for a single body. The result is the named type with its declared
type parameters. The constructor supplies the public argument labels even
when a private helper uses different names.

```terlan
pub struct Warehouse {depot: String, label: String}.

struct Inputs {}.
const INPUTS = Inputs {}.

(inputs: Inputs) prepare(key: String, name: String): Warehouse ->
    Warehouse {depot: key, label: name}.

pub constructor Warehouse(depot: String, label: String) ->
    INPUTS.prepare(depot, label).
```

Calling `Warehouse(label = "Central", depot = "main")` passes `"main"`
to `key` and `"Central"` to `name`. Callers cannot use `key` or `name`
as constructor labels.

For several cases of the same signature, end the signature with a period
and follow it with pattern clauses. For example, replace the constructor
above with this one to use the depot name when the label is empty.

```terlan
pub constructor Warehouse(depot: String, label: String).
Warehouse(key, "") -> Warehouse {depot: key, label: key};
Warehouse(key, name) -> Warehouse {depot: key, label: name}.
```

`Warehouse(label = "", depot = "main")` binds the arguments in signature
order before matching. The first clause sets both fields to `"main"`.
Clauses are tried in source order and may use a `where` guard. Declare a
separate signature for a different argument count.

Use the braced form for an explicit result type. Each clause declares
its own result, so checked construction can return `Option[T]` or
`Result[T, E]`.

### Named tuple constructors

The self-hosted compiler derives a constructor for a transparent tuple alias
when every field has an identifier label. Parameters follow declaration order.
The same value can still be written as a named tuple literal.

```terlan
module app.TupleExample.

pub type WarehouseKey = {tenant: String, depot: String}.

key(make: (String, String) -> WarehouseKey): WarehouseKey ->
    make("east", "main").

pub main(): Bool ->
    key(WarehouseKey) == WarehouseKey("east", "main")
        and key(WarehouseKey) == {tenant: "east", depot: "main"}.
```

An explicit constructor group takes precedence, including its visibility
and return type. Opaque aliases, positional tuples, mixed tuples and
quoted labels do not receive this derived constructor.

## Native declarations

Use a bodyless typed declaration to select a native implementation:

```terlan
module std.vm.DistributedState.

@compiler.native
pub version(sequence: Int, node_id: String): Version.
```

The default operation key is the module path with each segment converted to
lower snake case, followed by the callable name. The declaration above binds to
`std.vm.distributed_state.version`. Receiver methods use the same rule
and include the receiver in their native parameter list.

Keep an explicit key when a callable aliases a differently named operation:

```terlan
@compiler.native {std.native.collections.vector.length}
pub (vector: Vector[T]) len(): Int.
```

Renaming a module or callable changes its inferred key. Add an explicit key
when relocated source must keep calling the original native provider.

Native declarations retain normal signature and parameter-default checks.
Installed operation arities are checked, and an unknown inferred operation in
an inventoried Rust standard-library namespace is an error. External packages
and VM service bindings retain their provider-owned
binding identities. Native calls do not acquire inferred purity from an absent
body. Ordinary `.terl` functions still require implementations. Older explicit
keys and placeholder bodies remain accepted for compatibility; new native
declarations need neither an arrow nor a `native.` body.

## Structs

A struct gets a field constructor unless its defining module declares a
constructor with **the same name**. For a public struct, callers in other
modules may also use that field constructor. Supply positional arguments in
field order, followed by any named arguments. A named argument overrides
the field default. Fields without defaults are required. An importer cannot
supply private fields.

A default may read an earlier field directly by name, using `name` for a
public field or `#name` for a private field. It sees the supplied value when
the caller overrides that field. The initializer runs once even if multiple
defaults read it. Local record literals inside explicit constructors also
fill omitted fields.

A struct bound makes trait methods available in field defaults. Here
`value` is the receiver of `print()`.

```terlan
trait Printable[T] { (value: T) print(): String. }.
struct Text { s: String }.
impl Printable for Text { (value: Text) print(): String -> value.s. }.

struct Description[T: Printable] {
    value: T,
    text: String = value.print(),
}.
```

`Description(Text("North")).text` evaluates to `"North"`. Passing
`text = "South"` skips the default. The type of `value` must still
implement `Printable`.

In `Point {x, y}`, the local names supply the fields of the same name.
Given an existing point `p`, use `let next = p {x, y: 7}` to create a copy
with a new `x` and `y`. The original `p` keeps both values. The space before
the brace distinguishes a record update from a custom raw block.

```terlan
pub struct Page {
    number: Int,
    size: Int = 20,
}.

pub constructor FirstPage {
    (): Page -> Page(number = 1)
}.
```

Here `FirstPage()`, `Page(1)` and `Page(number = 1)` all produce the same
value. Declaring `FirstPage` leaves the field constructor for `Page` in
place, even though its result type is `Page`.

A same-named constructor replaces the entire implicit overload set and
controls its own parameter defaults. This includes a constructor in the
struct's `impl` block. In either form, only the defining module can use
a raw struct literal to create that type. A renamed import has the same
restriction. A public factory can still call a private constructor.

```terlan
pub struct Ticket {
    #count: Int,
}.

constructor Ticket {
    (count: Int): Ticket -> Ticket {#count: count}
}.

pub constructor Single {
    (): Ticket -> Ticket(1)
}.
```

An importer can call `Single()` and use `Ticket` in signatures. Calls such
as `Ticket(2)` and `Ticket(count = 2)` are private. Keep invariant-bearing
fields private as well. Constructor visibility governs new construction,
while field visibility governs updates to existing values.

Struct inclusion is compile-time expansion, not class inheritance. Inclusion
copies fields and eligible receiver functions from included parent structs. It
does not create subtyping, runtime parent objects, implicit coercions, virtual
dispatch, or true inheritance.

Local inclusion chains expand every ancestor regardless of declaration order,
preserving field defaults and visibility. Cycles and inherited field conflicts
are errors; an invalid inclusion graph is rejected before expansion is published.

A concrete struct can give an inherited private field a default using
`#name = expression`. The field must be required and come from exactly one
included struct in the same module. The compiler checks the expression
against the inherited type after substituting type arguments. The field
keeps its original position and remains private.

```terlan
struct Values[T] { #state: T, value: T = #state }.
pub struct Counter includes Values[Int] { #state = 0 }.
```

Here `Counter().value` is zero. A string default fails the type check even
if the program never constructs a `Counter`. With multiple included structs,
only one may declare `#state`. Two declarations conflict even if both use
`Int`. New fields and public fields still require explicit type annotations.

Method conflicts are errors unless an override rule
is later introduced. Traits are not included with `includes`; trait conformance
is expressed with `implements` or explicit `impl` declarations.

Struct visibility and construction authority are separate. `pub struct User`
exports the type identity so other modules may name `User` in signatures, fields,
and type arguments.

## Methods

A method may only be declared in the module that defines its receiver type.
Method identity is keyed by receiver type, method name, and method arity.

Public APIs use capability ownership as their default shape. When an operation
observes, transforms, validates, converts, iterates, or mutates an existing
value, and that value's type determines the operation, declare the operation as
a receiver method on that type. This keeps the type's usable vocabulary
discoverable from the value itself. The same declaration remains callable in
qualified receiver-first form for compatibility; do not maintain a duplicate
free-function implementation.

For a receiver such as `(value: Box[Item])`, write only the independent
parameter in `transform[Output]`. Given a `Box[Int]` and a callback
`label` of type `(Int) -> String`, prefer `value.transform(label)` or
`value.transform[String](label)`. The full call is
`value.transform[Int, String](label)`. In a full list, omitted receiver
parameters come first in receiver order, followed by written parameters
in declaration order. A method that explicitly declares `[Output, Item]`
keeps that order. Keep any parameters that carry bounds.

Keep an operation as a module function when there is no existing owning value:
constructors, factories, constants, and target-directed parsing are the common
cases. Keep genuinely cross-shape algorithms in traits or explicit modules,
while projecting concrete type capabilities as receivers where useful. Public
struct fields remain direct field access rather than zero-work accessor methods.

Higher-order receiver methods are effect-polymorphic. A combinator that adds no
effect of its own may be `@pure` even when it invokes callback parameters. Its
call is pure only when those callbacks are proven pure; passing an effectful or
unproven callback remains legal in ordinary code and makes the complete call
effectful.

Receiver mutability belongs to the receiver binding inside the receiver
parentheses:

```terlan
pub (values: Vector[T]) len(): Int ->
    ...

pub (mut values: Vector[T]) push(value: T): Unit ->
    ...
```

Call sites do not carry mutation markers. Mutability is part of the method or
trait contract, so `values.push(item)` can update/rebind the receiver when
`push` is declared with `mut`, while read-only methods such as `values.len()`
remain observational.

## Modules And Imports

Terlan module paths are package-rooted dotted names. A module path begins with a
lower-case package segment and may continue with lower-case package segments or
upper-case public module namespace segments. This supports source paths such as
`std.core.Bool` while keeping package roots lower-case.

A module may expose a primary type whose name matches the final module segment,
similar to a typed default export. This is semantic resolution, not parser
behavior: the grammar preserves the path, and the resolver decides whether a
primary type exists and is visible.

Importing a type admits the operation namespace defined by its provider module.
Receiver calls need no separate function import, and static calls use the local
type name. Constructors remain explicit value imports:

```terlan
import std.core.Option.
import std.core.Option.{Some}.

pub present(): Option[Int] -> Some(7).
pub value(option: Option[Int]): Int -> option.with_default(0).
pub static_value(option: Option[Int]): Int -> Option.with_default(option, 0).
```

An explicit function import remains available when an unqualified call is
intentional. It is lexical convenience, not a prerequisite for using an
inherent operation:

```terlan
import std.core.Option.{with_default}.

pub value(option: Option[Int]): Int -> with_default(option, 0).
```

Type imports do not introduce unqualified function names. Trait or extension
methods from another provider also require their own imports.

The resolver checks explicit selections against the loaded provider, including
unused names and the original names of aliases. Selecting a callable requires
at least one public overload. A private receiver method stays private even
when named explicitly. Source diagnostics can identify a private declaration.
An interface that omits it reports an unknown import.

Selecting operations can make the provider's owner type available by its
short name. Conflicting imported owners require an alias. An implicit owner
cannot replace a language type. For example, `import sample.Array.{sum}.`
leaves `Array[2, Int]` as a fixed array. Use
`import sample.Array.{Array as NativeArray, sum}.` to name both types.

Selective imports preserve identifier class. A lower-case imported symbol must
use a lower-case alias. An upper-case imported symbol must use an upper-case
alias. The parser does not distinguish type names from constructor names during
import parsing; semantic analysis owns that distinction.

Wildcard imports use the braced selector form:

```terlan
import std.core.Option.{*}.
```

Path-style wildcard imports such as `import std.core.Option.*.` are not
canonical.

## Raw blocks

A lowercase identifier immediately followed by an opening brace introduces
a raw block. Reserved forms have their own parsing rules.

Raw payload delimiters nest. Quoted text (single or double quotes) and `//` or
`/* ... */` comments shield their braces from delimiter balancing. Backslashes
escape the next character both inside and outside quotes; escaped braces do not
change nesting depth. The backslash and escaped character remain in the payload.
Block comments end at the first `*/`.
The raw payload retains its original whitespace, comments, and Unicode text;
these characters are not ordinary Terlan expression tokens. The shared corpus
checks this preservation, nesting, malformed delimiters and quotes, and complete
input consumption. Tree-sitter balances nested payloads while retaining raw
contents as opaque text.

Use `pool.sql[Row] { ... }` for a query on an existing PostgreSQL pool.
Within a transaction, `connection.sql[Row] { ... }` uses that exact session,
including uncommitted changes, savepoints and row locks. The transaction
callback owns commit and rollback. Handles belong to the calling actor and
expire when their owner or transaction ends. An explicit receiver never
falls back to a database URL. Only interpolations bind SQL parameters.

Standalone `sql[Row] { ... }` uses `TERLAN_DATABASE_URL` or `DATABASE_URL`.
Each form takes exactly one complete `TypeExpr` as its result annotation,
including applied types such as `List[Row]`. Typed SQL permits whitespace before
the payload. The shared
corpus checks result types, escaped braces, and interpolation boundaries.
`sql` remains an ordinary identifier in function calls, declarations, values,
and named arguments.

Typed SQL uses the `SqlRawBlock` / `SqlRawText` lexical mode. SQL single and
double quotes (including doubled quote escapes), case-sensitive dollar-quoted
strings, `--` line comments, and nested `/* ... */` comments shield braces and
`${...}` from Terlan parsing. Dollar tags are empty or ASCII identifiers.
A dollar quote cannot start immediately after a Unicode letter or number,
`_`, or `$`. For example, the check mark in `✓$tag$` allows a quote to
start, while the letter in `名$tag$` keeps the suffix in the identifier.
Unterminated quoted regions, comments, or payloads are rejected. The shared
corpus checks these boundaries, including Unicode and adjacent dollar tokens.

During lowering, each `${...}` outside SQL quoted text or comments must contain a
nonempty, complete Terlan expression. These are contextual checks; the editor retains the SQL
payload without validating its interpolation expressions. SQL statement validity
and result typing belong to later compiler stages.

Built-in forms such as `html { ... }` are reserved and parse as dedicated source
constructs.

## Native Capabilities

Native implementations are declared with `@compiler.native` on bodyless typed
functions or receiver methods. Native build integration belongs in the package
manifest (for example, `[native.rust]` in `terlan.toml`). There is no source-level
`native target { ... }` configuration or `native core module` declaration.

VM native capability metadata is expressed through ordinary annotations on
ordinary declarations.

Compiler-owned Rust-backed standard operations use stable compiler-owned
operation ids. Native implementation details are package metadata and VM adapter
concerns, not separate source grammar.

## Higher-Kinded Types

Higher-kinded type parameters are canonical syntax for advanced functional
abstractions over type constructors. `F[_]` declares a unary type constructor
parameter, while `M[_, _]` declares a binary type constructor parameter.

Variance markers are part of the source contract, but semantic enforcement is
staged behind kind checking and trait-resolution support.

## Structural Implications

Use `=>` to require public fields on a generic parameter.

```terlan
pub display_name[T => {name: String}](value: T): String ->
    value.name.
```

An implementation can also bind a parameter directly in its trait arguments.
Here `Viewer` supplies the receiver and `T` describes the argument.

```terlan
pub struct Viewer {}.

pub trait Show[C, T] {
    (viewer: C) show(value: T): String.
}.

pub impl Show[T => {name: String}] for Viewer {
    (viewer: Viewer) show(value: T): String -> value.name.
}.
```

The compiler checks the requirement even if the body never reads the
field. Generic callers can forward a stronger requirement, and the fields
can appear in any order. Missing, private or incompatible fields produce
`lower.generic`. Accessing a field outside the declared shape produces
`lower.type`. A structural requirement needs at least one named field.
The arrow is restricted to binders and cannot appear in runtime expressions
or nested type arguments.

## Varargs

Varargs parameters bind all remaining positional values into one list value
inside the callable body. The repeated parameter must be last and cannot declare
a default value.

## Canonical Formatting

`terlc fmt` owns source layout. Canonical Terlan uses four-space indentation
and a 100-column target. Calls, collections, records, maps, and declarations
that do not fit are written one item per line; multiline comma-separated forms
carry a trailing comma wherever the grammar permits it. Fluent call chains put
each method on its own continuation line. `case` and `if` arms are indented one
level inside their structural block, and imports are normalized into a stable
order.

Run `terlc fmt <path>` to rewrite a directory, or `terlc fmt --check <path>...` to
verify it without mutation. Formatting is deterministic and idempotent.
Generated files marked with both `@generated true` and `@do-not-edit true`
remain owned by their generator and are skipped during recursive formatting.

## Let Expressions

Boolean conjunction and disjunction use the canonical keyword operators `and`
and `or`. Symbolic aliases such as `&&` and `||` are not Terlan source syntax.

A `let` expression binds exactly one variable followed by a required result
expression. Its left-hand side is never a pattern or discard. Consecutive
bindings are recursive let expressions, so every local binding repeats the
`let` keyword.

```terlan
let x = expr; x.
let x = 1; let y = 2; x + y.
```

Discarding within refutable sequencing uses the wildcard pattern with `<-`:

```terlan
_ <- effect();
continue().
```

The wildcard always succeeds, so this form evaluates the source once, discards
its value, and continues without adding a mismatch result type.

Bindings never double as return values. The final expression after the binding
sequence is the value of the `let` expression. The retired implicit form
`let x = 1; y = 2; ...` and comma-grouped bindings are rejected. Run
`terlc fmt --migrate-repeated-lets <path>` on 0.0.6 source to migrate implicit
continuation bindings.

One lexical region cannot introduce the same immutable name twice. Function
parameters and the function body's top-level sequential `let` chain share a
region, so `run(x) -> let x = ...; ...` is rejected rather than treated as an
assignment or equality assertion. Structural patterns also reject duplicate
names. Use a guard or explicit `==` for an identity condition.

Intentional shadowing remains valid in a genuinely nested branch, lambda,
comprehension, or handler scope. The nested name denotes a fresh identity and
does not alter the outer value. See
`docs/compiler/TERLAN_BINDING_IDENTITIES.md` for the complete region contract.

A bare refutable continuation uses `<-`. On success, its pattern bindings are
available to the remaining expression. On mismatch, the unmatched value is
returned unchanged. Consecutive refutable continuations run once from left to
right, and each later right-hand side may use names bound by earlier steps:

```terlan
Ok(user) <- Users.find(id);
Ok(account) <- Accounts.find(user.account_id);
Ok(account).
```

An explicit shared fallback uses grouped refutable `when`. The first mismatch
dispatches its value to the fallback clauses. Success-bound names are available
to later bindings and the final expression, but not to the shared fallback:

```terlan
when {
    Ok(user) <- Users.find(id);
    Ok(account) <- Accounts.find(user.account_id)
} else { Err(reason) };
Ok(account).
```

A forwarded variant such as `Err(reason)` means `Err(reason) -> Err(reason)`.
It matches the failed input, binds the payload, and constructs the variant
in the result type. The success type can change. Every matching clause must
agree on the type of each captured name. Use an explicit arrow to transform
the payload, add a guard, or match a nested pattern.

A single local name in the entire `else` block means `_ -> name`. The name
must already be in scope before the `when`. For example, an empty list
returns the current accumulator. A nonempty list continues the recursion.

```terlan
sum(values: List[Int], total: Int): Int ->
    when { [head | tail] <- values } else { total };
    sum(tail, total + head).
```

The `else` block must supply a fallback. The wildcard `_` discards a
value, so it needs an explicit body such as `_ -> 0`. A trailing semicolon
after the last arm is optional.

## If Expressions

An `if` expression requires at least one clause. A `case` expression can
have an empty arm list at parse time. The type checker still checks
exhaustiveness against the subject type.

```terlan
if {
  ready -> run();
  _ -> wait()
}
```

Target profiles must require exhaustiveness before backend emission. For
boolean-style conditions, use explicit `true`/`false` clauses or a final `_`
fallback clause.

## String Capture Patterns

String capture patterns combine literal segments with `${name}` or
`${name: Type}` captures. An inferred capture has type `String`:

```terlan
let "assets/${bucket}/${file}.txt" = path;
bucket + "/" + file.
```

A typed capture converts the delimited text to the declared type before the
clause is selected:

```terlan
case request_line {
    "GET /users/${id: Int}" where id > 0 -> id;
    _ -> 0
}.
```

Captures are ordinary patterns and are valid in `let`, `case`, function-head,
and lambda positions. A `where` guard may constrain captured values. Every pair
of adjacent captures must have a non-empty literal delimiter; otherwise the
capture boundary is ambiguous and parsing fails.

Matching covers the entire string. An intermediate delimiter ends a capture at
its first occurrence; a trailing literal is an anchored suffix, and a final
capture consumes the remainder. String captures may be empty. Native typed
captures support `String`, `Int`, finite `Float`, and `Bool`; failed conversion
makes that clause fail before its guard runs. Other capture annotations produce
a compile-time conversion diagnostic rather than an interpreted fallback.

## Shape Synonyms

Shape synonyms are the reserved source form for reusable compile-time match
aliases. They use `shape` and `=`, not `pattern`, `=>`, or `->`:

```terlan
shape OkResponse(body) =
  {status, body} where status in 200..299.

pub shape UserAsset(id, file) =
  "users/${id: Int}/assets/${file}".

shape Route(method, path) =
  {method, path}.

pub user_id(request: Dynamic): Int ->
  case request {
    Route("GET", "/users/${id: Int}") -> id;
    _ -> -1
  }.
```

The intended semantics are compile-time expansion into ordinary pattern and
guard logic. A shape synonym must not allocate a wrapper, construct a runtime
value, or introduce a new nominal type. Exported shapes will become part of a
module's public matching API.

Current 0.0.7 status: shapes expand into ordinary patterns before typechecking
and execute through CoreIR and the VM in case clauses, function heads,
comprehensions, ordinary fallible lets, and grouped fail-fast lets. Shape guards
compose with explicit guards and comprehension filters. Local and imported
public shapes support tuples, lists, maps, records, constructors, typed string
captures, nesting, and hygienic private bindings. Generated JavaScript supports
the same expanded structural forms covered by the shape gate. Duplicate
bindings, recursive or ambiguous expansion, impure or non-Boolean guards, and
malformed typed captures fail before runtime with stable diagnostics.

Route matching should use ordinary pattern matching and shape/extractor
composition, as in `Route("GET", "/users/${id: Int}")` above. The route shape
adds no runtime wrapper; the method literal and typed path capture are ordinary
patterns after expansion. Terlan does not have route-specific grammar for HTTP
dispatch.

## Identifiers

Reserved words are matched before identifiers. A lower-case identifier token must
not have the same source spelling as any reserved word. There are no reserved
upper-case words.

Source identifiers use explicit roles:

- `NameRef` for syntactic name positions.
- `ConstructorAtom` for constructor-pattern heads.

Terlan does not treat bare identifiers as atoms. `Atom["name"]` is the
language-neutral primitive for stable symbolic singleton values.
Colon-prefixed and single-quoted atom spellings are rejected, including in
patterns and type annotations. Values and types use the same quoted payload
syntax.

## Calls

Call expressions are written `Name(...)` and are resolved semantically as either
function calls or constructor calls depending on declaration context.

Function-value invocation uses ordinary postfix call syntax: `f(10)` invokes the
value of `f` as a callable value.

Function-head pattern parameters may destructure a typed argument directly in
the function head. The pattern annotation belongs to the whole pattern:

```terlan
pub add({left, right}: {Int, Int}): Int ->
    left + right.
```

Clause-style heads use the same spelling:

```terlan
pub describe({status, body}: Dynamic): String.
describe({200, body}) -> body;
describe(_) -> "unknown".
```

Pattern-first aliasing keeps the whole value and its destructured bindings:

```terlan
pub full_name({name, family_name} = user: User): String ->
    user.id.to_string() + ": " + name + " " + family_name.
```

Reverse alias syntax such as `user = {name}: User` is rejected permanently.
Pattern parameters also reject default values; use plain named parameters for
defaults.

Receiver methods provide concise left-to-right composition without a second
call syntax. Free functions remain explicit calls, optionally split by named
bindings when a sequence needs intermediate values.

## Arrays and Lists

`Array[N, T]` contains exactly `N` elements of type `T`. Array literals use
`#[...]`, and bracket reads use zero-based indices:

```terlan
pub rgb(): Array[3, Int] -> #[255, 128, 0].

pub red(): Int ->
    let color = rgb();
    color[0].

pub first[const N: Int](values: Array[N, Int]): Int -> values[0].
```

The size is part of the type. A literal with a different element count cannot
satisfy an array annotation, and constant indices outside the known bounds are
rejected during typechecking.

Use `List[T]` and `[1, 2, 3]` for portable growable collections. Explicitly
imported array types, such as JavaScript's `std.js.Array.Array[T]`, retain their
own identity and take precedence over the built-in name in that module.

## Runtime Boundaries

Terlan source grammar does not include legacy runtime interop forms. Historical
compatibility lanes are validation artifacts, not source syntax obligations.

Process send/receive semantics are not core Terlan syntax. VM-owned messaging
behavior is modeled with ordinary typed libraries and compiler capabilities.

Raw pointer syntax is not part of ordinary Terlan source mode. Native memory work
is expressed through typed abstractions such as fixed arrays, buffers, resources,
opaque native handles, and explicit native boundaries.
