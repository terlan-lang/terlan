# Terlan Grammar Notes

`TERLAN_SYNTAX_SPEC.ebnf` is the only authored compiler syntax grammar.
`terlan-generated-parser` generates LALRPOP input from it during the Cargo build,
then compiles the generated recognizer. No handwritten LALRPOP grammar, alternate
production parser, retry parser, or grammar synchronization marker remains.

The EBNF compiler, parser generator, generated recognizer, shared lexer,
source adapter, and semantic lowering live in separate crates. Scanner and
lowering edits reuse the generated recognizer; grammar generation is rebuilt
when its grammar or generator inputs change. Generated Rust and LALRPOP files
live only under Cargo's build output directory.

Source, metadata, expression, pattern, and type entries share one generated
automaton. The source adapter supplies internal entry markers defined by the
EBNF; users cannot select an entry through source text. Fragment results retain
their original rule roots and lexical byte spans. Synthetic EOF errors are
normalized before diagnostics so trailing trivia still points to source end.

Fixed parser regression fixtures preserve independently captured ASTs, errors,
headers, token labels, and byte spans from the migration. They are expectations,
not a second grammar. The `generated-parser-contract-check` and
`syntax-parser-check` Make targets exercise generation and compiler integration.

This README owns the explanatory material: source conventions, semantic notes,
examples, and design rationale.

## Contract And Contextual Rules

The EBNF and the contextual restrictions documented here define canonical
source syntax. The production recognizer is the generated LALRPOP parser;
validation and AST lowering follow recognition. Tree-sitter is an editor
grammar with recovery support, not a second compiler validator. A disagreement
with this contract is a specification or implementation bug to resolve with
tests, not an alternative language definition.

`SyntaxSpec` consumes the complete input. `EOF` is an end-of-input condition,
not a source token; trailing whitespace and comments are permitted.

- A comprehension starts with a generator: `[x | x <- xs, x > 0]`.
  `[head | tail]` is list construction. A filter cannot precede the first
  generator, and a comma-separated sequence of filters alone is invalid.
- Positional call arguments precede named arguments. `f(1, value = 2)` is valid;
  `f(value = 2, 1)` is rejected during lowering. The compact `CallArgList`
  production intentionally leaves this ordering to contextual validation.
- Module calls use dotted imported namespaces, such as `Console.println(value)`.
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
  `(router: Router) filter(filter: RequestFilter): Router`. Named trait
  arguments preserve shared concrete types. Declare type parameters and their
  bounds together in square brackets. For example, `keep[T: Show + Equal, U]`
  declares two parameters and requires both traits on `T`. An explicit
  application such as `run[M: Strategy[M, State], State]` keeps the supplied
  trait arguments in order. Functions, receiver methods, trait methods,
  implementations, interfaces and scripts all use the same syntax. Separate
  constraint lists and angle brackets in a callable head are syntax errors.
- Ordinary expression assignment targets indexed locations. Plain `x = y`
  is not general expression assignment; script bindings and named arguments
  have separate rules. `mut` receiver behavior is described under Methods.

The EBNF contract tests check production structure and reachability. Parser
regressions check acceptance, rejection, and AST classification; the Tree-sitter
corpus checks editor trees. Production recognition executes the EBNF through the generated LALRPOP parser;
the independent test recognizer and fixed AST fixtures provide separate checks.

## Shared Syntax Conformance Corpus

[`syntax_conformance.json`](fixtures/contract/syntax_conformance.json) maps each
named case to an EBNF production, independent EBNF acceptance, compiler acceptance
or rejection, and a compact AST shape for accepted input. Contextual rejections
can also pin a diagnostic.
The source examples and exact editor trees live in
[`syntax_contract.txt`](../../tree-sitter-terlan/test/corpus/syntax_contract.txt).
The Rust conformance test reads that same file; there are no copied compiler
fixtures to synchronize. Manifest schema 2 requires an `ebnf` outcome for every
case and a `contextual` explanation whenever grammar and compiler acceptance
differ. For example, the EBNF accepts positional arguments after named ones;
the documented static syntactic constraint rejects them.

The test-only reference recognizer lowers the EBNF contract into productions
and uses an Earley chart to check complete `SyntaxSpec` membership. It shares
the EBNF reader, but does not call Terlan's lexer, parser, or AST lowering.
Identifier, binding, and number patterns come from the EBNF and match whole
lexemes. An independent scanner implements the quoted-string predicate,
including nested strings and comments in interpolation islands.
Its independent lexical boundary policy handles global reserved
words, longest punctuation, whitespace, line comments, and block comments.
Reserved words must be kept consistent with the language's lexical policy;
contextual keywords remain available as identifiers.

Tree-sitter checks every expected tree, including `ERROR` and `MISSING` nodes
for recovery cases. The manifest distinguishes editor recovery from ordinary
acceptance and requires a reason whenever editor and compiler acceptance differ.
It currently records the editor's permissive named-argument ordering, type
list trailing commas, and spacing before custom raw blocks. These are visible
conformance differences, not compiler
syntax extensions. All examples are syntax tests; names and declared return
types need not form a well-typed program.

Run `make syntax-contract-check` for the combined gate. The compiler cases also
run in the ordinary Rust suite and `syntax-parser-check`; editor cases
run through `npm run check:cli` in `tree-sitter-terlan`.

Changes to accepted syntax or tree interpretation must update the relevant
production or contextual rule and its positive/negative examples in the same
change. Review editor tree updates before accepting them. Do not change an
expected rejection merely to make a parser regression pass. New editor gaps
require an explicit reason in the manifest. Renamed or missing rules, duplicate
case IDs, unlisted source cases, missing AST expectations, unexplained divergence,
and EBNF/compiler/editor outcome drift fail the gate.

This corpus covers the initial high-risk rules rather than the whole language.
The reference recognizer is a bounded test oracle, not the production parser.
It supports the EOF, quoted-string, string-character, balanced raw-text, and SQL payload
predicates used by these cases. Character classes and unknown predicates are
not implemented. If an otherwise unsuccessful recognition encounters an
unsupported predicate, it reports an error instead of treating the input as
rejected. State-budget and
input-size exhaustion also fail the test. This corpus does not establish
whole-language equivalence, embedded-language validation, or AST semantics for
the EBNF. Extend the corpus and lexical/predicate coverage together.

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

An explicit constructor's declared result is an ordinary `TypeExpr`; it is not
restricted to the type named by the constructor declaration. Checked
construction can therefore return `Option[T]` or `Result[T, E]`, while an
infallible constructor can return `T`. This is a type-level capability, not a
compiler-owned validation annotation or a required standard-library trait.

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

@target.vm {process_mailbox: true}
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

A default may read an earlier field using `self.name` or `self.#name` for
a private field. It sees the supplied value when the caller overrides that
field. The initializer runs once even if multiple defaults read it. Local
record literals inside explicit constructors also fill omitted fields.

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
controls its own parameter defaults. A private one prevents importers from
calling the field constructor, including through a renamed import.
Raw struct literals such as `Page {number: 1}` are confined to the defining
module. A public factory can still call the private constructor.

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
`${...}` from Terlan parsing. Dollar tags are empty or ASCII identifiers; a
dollar quote cannot start immediately after an alphanumeric character, `_`, or
`$`. Unterminated quoted regions, comments, or payloads are rejected. The shared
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

The implication arrow is accepted only as generic-parameter shorthand for a
closed structural field requirement:

```terlan
pub display_name[T => {name: String}](value: T): String ->
    value.name.
```

Implication targets must contain at least one named field. `=>` is not a runtime
operator, conversion, field decorator, or ordinary type-expression relation.
The parser, formatter, EBNF, and editor grammar preserve this form. Callable
typechecking grants only the declared fields inside the generic body, validates
local and imported closed struct shapes at call sites, recursively validates
nested shapes, permits constrained generic callers to forward stronger
evidence, and applies the same rules to generic receiver methods. Missing,
incompatible, private, or dynamic evidence fails closed with
`unproven_implication`; field access outside the active shape reports
`implication_scope_error`. Implications do not create runtime wrappers or
symbols.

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
} else {
    Err(reason) -> Err(reason)
};
Ok(account).
```

## If Expressions

Ordinary `if` expressions are clause-based. Grouped refutable `when` is the
distinct form described above and uses `else` for its shared fallback.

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
