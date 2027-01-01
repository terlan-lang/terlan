# Terlan Core Typing Spec

This document is the human-readable typing contract for the Terlan core
language accepted into typed CoreIR. The canonical syntax remains
`docs/grammar/TERLAN_SYNTAX_SPEC.ebnf`; this document defines what selected
forms mean after name resolution and typechecking.

The machine-readable companion index is
`docs/compiler/type_spec/terlan_core_typing_spec.toml`.

The [self-hosted calculus](calculus/README.md) fixes a fragment of these
rules, relates its judgments to the frontend and VM, and separates the
written metatheory from executable checks. Run `make calculus-check` with
freshly built tools. The indexed CoreV0 classifications retain their
original scope.

## Typing Judgment

The core judgment is:

```text
Gamma; Delta; Kappa; Constraints |- expr : Type
```

- `Gamma`: value environment for local bindings, parameters, functions, and
  callable values.
- `Delta`: type environment for aliases, opaque aliases, structs,
  constructors, traits, and imported interfaces.
- `Kappa`: kind environment for type variables, variance markers, and
  higher-kinded arities.
- `Constraints`: trait obligations, target requirements, native-boundary
  capabilities, and effect/capability facts.

The result is a resolved Terlan type that can be attached to CoreIR or a stable
diagnostic that rejects the form before backend lowering.

## Core Rule Families

### Imports and declared type names

An ordinary import selects exported declarations. A declaration can supply a
value, a type, or both; its use determines which facet is required. There is
no separate source import category for types.

```terlan
import app.domain.{Customer}.
import std.core.Result.{Err, Ok, Result}.
import std.http.{Request, Response}.
```

`Err` and `Ok` name types and their constructors. `Result` names the union type.
One selection makes every exported facet of that declaration available. The
formatter merges repeated selections from the same provider into one import.

Every type name in a declared signature must resolve to a local declaration,
an explicitly imported declaration, a valid qualified provider declaration,
a compiler primitive, or a type parameter bound by the declaration's syntax.
Unknown and unimported names are errors; capitalization does not introduce an
inferred type parameter. Ordinary generic functions bind parameters with
square brackets, for example `identity[T](value: T): T`.

### Literals

Integer literals have type `Int`.

```text
----------------
Gamma |- n : Int
```

CoreV0 uses a binary/string payload for string literals. Production CoreIR
retains the source type `String` where the compiler preserves that distinction.

### Integer bitwise operators

`Int` is a fixed signed two's-complement `i64`; it is never pointer-sized.
Bitwise complement (`~`), intersection (`&`), exclusive-or (`^`), union (`|`),
left shift (`<<`), and right shift (`>>`) accept only `Int` operands and return
`Int`.

Left shift discards bits shifted beyond bit 63, fills low bits with zero, and
interprets the resulting 64-bit pattern as a signed `Int`. Right shift is
arithmetic and therefore sign-extends negative values. A shift count must be in
the inclusive range `0..63`; any other runtime value fails with the stable
`invalid_shift_count` status instead of inheriting host-language behavior.

The normative precedence, from tighter to looser within this family, is shift,
`&`, `^`, then `|`. Arithmetic binds more tightly than shifts; comparisons and
Boolean `and`/`or` bind less tightly.

### Variables

Local variables are looked up in `Gamma` by compiler-owned binding identity,
not by spelling alone. Source names are resolved to `CoreBindingId` before the
string-keyed type environment is populated. Two same-spelled declarations in
one `CoreBindingRegionId` are rejected; a nested lexical region may introduce a
fresh identity without replacing the outer binding.

```text
Gamma(x) = T
------------
Gamma |- x : T
```

Checked CoreIR carries declarations, resolved reference targets, region IDs,
stable source paths, and a deterministic evidence fingerprint. Backends reject
missing or forged identity evidence rather than reconstructing scope from
names. The complete contract is in
`docs/compiler/TERLAN_BINDING_IDENTITIES.md`.

For the self-hosted frontend and VM, see [Resolved scalar expressions](calculus/RESOLVED_SCALARS.md).
It specifies `T-Var`, `T-Let` and `T-If` for a closed fragment and traces
a branch-local binding through fused comparisons. Its arena and slot IDs
belong to one compilation. The standalone VM image lacks the frontend
reference table and the stable CoreIR evidence described above.

#### Module-local typed constants in the self-hosted frontend

The following rule concerns a typed module constant initialized by a
constructor or receiver call. A local binding shadows the constant.
Otherwise a value reference can resolve to an earlier declaration in
the same module. The declared result type supplies the context for
checking its initializer, including the types of callback fields.
A constant does not become a source-level function.

Lowering gives the initializer a body with no parameters. Each evaluated
reference calls that body. A local `let` can retain the result of one
read. An unused initializer may be absent from the emitted program.
For example, two reads of a descriptor containing the remaining VM fuel
observe distinct amounts. Two reads of a local holding that descriptor
observe the same amount.

An ordinary caller can observe an initializer's effects. In a pure body
or a `where` guard, follow the resolved initializer, its receiver, and
the callback overload selected by its expected type. A reachable host
operation fails with `effect.pure` at the operation. This check includes
unselected branches of the chosen body. An overload with a different
arity does not contribute effects just because its name matches.

An indirect call can return to the same initializer. Purity analysis
visits each body once and still checks the other outgoing calls.
Execution follows ordinary recursive call rules, including the VM's
fuel limit. Purity alone gives no termination guarantee. These are
production rules tested by [ConstantTest](../../compiler/frontend/tests/frontend/runtime/ConstantTest.terl).
They do not extend the closed scalar calculus or the rules for literal
aliases and array widths.

### Transparent type projections

When a transparent alias names one of its own type parameters as its
entire body, the result is the argument bound to that parameter.
For example, `type Value[K, V] = V.` makes `Value[Int, String]` equal
to `String`. The same rule applies when a higher-order alias selects
`Value` as its type constructor. Opaque aliases retain their identity.

### Tuples And Lists

Tuple expressions preserve positional element types.

```text
Gamma |- e1 : T1 ... Gamma |- en : Tn
-------------------------------------
Gamma |- {e1, ..., en} : {T1, ..., Tn}
```

List expressions are homogeneous in the initial core model.

```text
Gamma |- e1 : T ... Gamma |- en : T
-----------------------------------
Gamma |- [e1, ..., en] : List[T]
```

### Calls

In value position, a concrete type can qualify an immutable method.
For example, if `(item: Item) add(n: Int): Int` is visible and unique,
`Item.add` has type `(Item, Int) -> Int`. The caller supplies the receiver
first. An existing field projection wins when both names match. A method
requiring writeback, implicit trait arguments, generic instantiation or
variadic arguments cannot supply this reference.

Named calls resolve to a function signature before CoreIR lowering.

```text
Gamma(f) = (T1, ..., Tn) -> R
Gamma |- a1 : T1 ... Gamma |- an : Tn
-------------------------------------
Gamma |- f(a1, ..., an) : R
```

For an ordinary parameter of type `List[U]`, a local reference of
type `List[V]` can supply the argument when `V` is a complete, named
alternative of `U`. Resolve the alternative by declaration identity
and compare its instantiated type arguments exactly. For example, a
`let` or `when` binding of `[Some(1.0)]` keeps type `List[Some[Float]]`
after a call accepting `List[Option[Float]]`. The call reads the
existing tags and payloads. This rule gives no conversion in reverse,
for a receiver, or for an arbitrary type constructor. Both the package
checker and call lowering use
[`list_variant_argument`](../../compiler/frontend/src/frontend/typing/ReturnChecks.terl).

Remote, scoped, receiver-method, and trait-target calls must preserve their
resolved identity and capability/effect metadata. Calls outside the structural
CoreV0 subset remain `proof-model-required` in the machine-readable index.

A valued type owns its alternatives. For example, given
`pub type Direction: Int = UP = 1 | DOWN = -1.`, the selected import
`import lib.Direction.{Direction as Sign}.` makes `Sign.UP` available.
Selecting `UP` as a module member fails with `import.member` on `UP`.
An expected `Direction` at a return or comparison cannot supply the
missing qualifier for a bare, unbound `UP`. The package checker
rejects that reference with `lower.type` even in an unused body.
When both operands of `UP != DOWN` are unbound uppercase names,
`lower.type` applies to the whole comparison. Declaring two constants
with those names makes the comparison legal if their types agree.
The [return checks](../../compiler/frontend/tests/frontend/runtime/ReturnChecksTest.terl)
and [constant tests](../../compiler/frontend/tests/frontend/runtime/ConstantTest.terl)
exercise both cases. An independently declared public constant of type
`Direction` can be selected by name. The [import diagnostics tests](../../compiler/frontend/tests/frontend/runtime/CallDiagnosticsTest.terl)
check both forms and the corresponding receiver conflicts.

A selected member import binds one local name to one provider and member.
Importing methods from two providers under the same local name causes
`import.conflict` even if their receivers differ. Give the imports distinct
names with `as`. A concrete receiver keeps its inherent methods under their
declared names. If the receiver has no such method under the written
spelling, an alias such as `advance as step` lets `r.step()` select
`advance` from that receiver's defining module. The same visibility,
overload, type argument, label and default rules apply. A method found
under its original name keeps precedence, including its arity errors.
The [linking tests](../../compiler/frontend/tests/frontend/linking/PackageTest.terl)
compare the resolved declarations for both spellings.

For a positional receiver call in the module defining an opaque alias,
first resolve the selector on the alias. Only if that lookup supplies
neither candidates nor an arity error may the checker look for an
inherent method on the immediate representation. Substitute the alias
arguments before checking the method's inputs and result. For example,
given `opaque type Balance = Map[Int, Float].` and `let m = b` with
`b: Balance`, the owner may read `m.get(k)` for `k: Int`. The result
has type `Option[Float]`. Lowering projects the payload for that use
of `m`. The binding retains type `Balance`. An importer cannot use
this lookup even if it imports the representation type and its method.
[MethodTest](../../compiler/frontend/tests/frontend/runtime/MethodTest.terl)
checks the read, key type, generic wrapper, precedence and client boundary.

Selecting a member restricts what the client can name. During package
assembly the self-hosted checker also checks completed return types in
unused functions of the supplied provider. For two public functions that
each return the wrong specialization of the same struct, either selection
reports `lower.type` at the first invalid return in declaration order.
Correcting that return exposes the second error even when the client
selects only the first function. This ordering is specific to these
return checks. Entry selection can still omit unused bodies from the
executable. See [ReturnChecks](../../compiler/frontend/src/frontend/typing/ReturnChecks.terl)
and [the two-client regression](../../compiler/frontend/tests/frontend/runtime/CallDiagnosticsTest.terl).

For a concrete receiver with several visible trait implementations, keep
each distinct method declaration that matches the receiver and arity.
A method visible by two import paths counts once. Match supplied labels
and check the argument types after substituting receiver and method type
arguments. Exactly one compatible declaration must remain. Return context
and declaration order cannot break a tie. The
[imported trait tests](../../compiler/frontend/tests/frontend/runtime/ImportedTraitTest.terl)
exercise nominal arguments, renamed imports, ambiguity and generic receivers.

#### Trait arguments in callable signatures

The receiver position comes from the trait's methods. Given a trait
`Read[Value, Source]` with method `(source: Source) read(): Value`, both
`get[T](source: Read[T]): T` and `keep[S: Read[T], T](source: S): S`
require one explicit trait argument. The first form gives the parameter a
fresh receiver identity. The second form also uses that identity in the result.
While linking signatures, check the number of independent arguments against
the resolved contract. Report `lower.generic` at the annotation even when the
declaration has no callers. This also applies to methods and defaulted inputs.

#### Variadic receivers and grouped constructor arguments

In the self-hosted frontend a final `...xs: T` binds one `List[T]`.
After matching the receiver and fixed arguments, check each remaining
argument against the same substituted `T`. Pack the values in source
order. A trait default uses the same rule. For example, with
`gather[A](...xs: A)`, the inputs `Input(4)` and `Input(5)` share
`A = Input[Int]`. Without an expected element type, replacing the second
input with `Input("id")` fails at `lower.generic`. Comparing the result to
a list of `Input[Int]` fixes the element type and the mismatched string
fails at `lower.type`.

The [varargs contract](../grammar/README.md#varargs) requires the repeated
parameter to be last and forbids a default. The grammar admits a wider
parameter list. The frontend checks these restrictions when parsing the
declaration and reports `decl.variadic` on the ellipsis. A trailing comma
alone is allowed.

A fixed receiver parameter of type `Input[A]` consumes one argument,
including when `A` is `std.core.Functional.Arguments[Int, String]`.
When a constructor supplies a callback of type `(A) -> M`, first try
the grouped input directly. Expansion of nested `Arguments` for the
constructor preserves left-to-right order and treats a tuple as one
input. It does not collect extra arguments to the enclosing method.
Source checking compares the expanded inputs with the selected constructor
even in an unused function. A type mismatch identifies the one-based
constructor position, counting each ungrouped argument as one position.
For example, with scope and key before a group of nine values and a
revision after it, the ninth value is argument 11 and the revision is 12.
See the [receiver and constructor checks](../../compiler/frontend/tests/frontend/runtime/ConstructorDiagnosticsTest.terl).

A function or receiver can opt into a flat positional call with
`@compiler.group {values: pair_columns}`. The key names one fixed
parameter. The value names a local two-argument function with a body.
The frontend validates both names even if the function is unused.
An ordinary matching arity takes precedence. When extra arguments are
present, the prefix and suffix keep their positions and the named
parameter consumes the intervening arguments. It cannot be combined
with a variadic tail.

The compiler checks adjacent pairs from left to right, carrying an
unpaired last value into the next round. Each pair has its own type
arguments and trait witnesses. A single input passes through unchanged.
The combiner contributes its effects only when called. See the
[flat and explicit five- and nine-column calls](../../compiler/programs/tests/factories/Columns.terl).

#### Names in a struct's impl block

Let `F` contain the field names visible in the owner's methods. It
includes fields contributed by included records, after resolving their
layouts. A named variant payload supplies its fields the same way.
For each method declaration `m`, require `m ∉ F` before checking calls.
This applies to private and public methods, including unused methods.
Arity and the type of the field do not affect the check. For example,
a callback named `transform` already occupies that name, even if a
method would accept different arguments.

Every parameter, local, pattern binder and lambda parameter inside a
method must also be fresh for `F`. The requirement applies to inferred
lambda parameters and unused bindings. Violations report `field.shadow`
at the conflicting declaration. Ordinary nested lexical regions retain
the rules of [binding identity](TERLAN_BINDING_IDENTITIES.md).

The private field `#count` and the public name `count` have distinct
spellings. A constructor takes explicit inputs before an instance exists,
so `constructor(count: Int) -> Row {count}` can initialize the field
`count`. Within methods, bare fields name the current instance's fields,
and sibling methods are callable directly. A function receiving an
entire instance takes it as an explicit argument. See the
[method tests](../../compiler/frontend/tests/frontend/runtime/MethodTest.terl)
and [record examples](../../compiler/programs/tests/records/Matrix.terl).

#### Included fields and constructor callbacks

In the self-hosted frontend a concrete record can specialize a required
private field inherited from its own module. Follow the inclusion path to
the declaring record and substitute the type arguments at each step.
The child may write `#state = expression` when exactly one included
record supplies the required private field. The substituted field type
is the expected type of the initializer, even if the child is never
constructed. An explicit annotation must match that type. The field
stays private. A sibling declaration, an imported field or an existing
default cannot be replaced this way.

A public field whose default directly reads `self.#field` remains readable
outside its declaring module. A caller cannot replace it by record update
or assign through it. This keeps a value such as a setter attached to the
private state that created it. The check uses the declaring slot even
when a child includes generic fields or a public alias exposes the record.
Ordinary public defaults and updates in the declaring module remain available.

The field keeps its storage position. Each initializer receives the
preceding fields of its own declaration in source order. Supplied values
are evaluated once. When a child default needs an earlier local value at
a later storage position, that value is initialized first.

A constructor used as a callback must respect the visible overloads.
For an included record with a derived constructor, project each required
input from the applied result type in field order. An input may itself
contain type parameters. For example, including `Base[Int]` with a field
of type `Option[T]` requires one `Option[Int]` argument. A required
private input remains restricted to its owner. An explicit constructor
prevents fallback to the derived layout.

For a fresh struct literal, check the defining module and the origin of
the constructor group. Outside the defining module, a public struct
admits field construction only when it has no explicit same-named
constructor. A constructor in the struct's `impl` block counts as
explicit even though it shares the struct's name token. The owner
may still build the representation in the constructor body. This
restriction concerns fresh literals. Record updates have their own
field access checks.

In a generic caller the supplied inputs can constrain the child's type
arguments. Its resulting record type can then constrain a separate result
parameter in the caller. The callback evaluates omitted defaults on each
invocation, and effect checking follows the selected initializers.
The executable checks in
[InitializerTest](../../compiler/frontend/tests/frontend/runtime/InitializerTest.terl)
cover these cases. They extend beyond the CoreV0 call fragment.

### Monomorphic opaque construction (T-OpaqueConstructor)

For this self-hosted fragment extend the judgment with the current module
`M` and enclosing constructor `E`. Let `D` be the defining module for
`P = Int`, a public opaque alias with one public explicit constructor
`k : Int -> Result[P, Int]` of the same name. The owner and declaration
identities come from the linked package. The frontend tracks the enclosing
constructor group by its local symbol. With one clause this identifies the
unique constructor. This rule assumes an unshadowed name resolved to P.

```text
M = D    E = k    Gamma |- x : Int
------------------------------------  T-OpaqueWrap
M, E |- P(x) : P

(M != D or E != k)    visible(k, M)    Gamma |- x : Int
---------------------------------------------------------  T-OpaqueCall
M, E |- P(x) : Result[P, Int]
```

Inside `Ok(Positive(value))` the inner operation targets the alias and
lowers to `CONSTRUCT` over the actual argument. In `admit` and the client,
the call targets the explicit clause. The result remains a Result. In the
owner outside the constructor, a wrong arity reports `call.arity`. Even
when a unary representation could accept the argument, a binary explicit
constructor prevents fallback to a unary raw wrap.

Return compatibility is directional. In this fragment the defining module
may project a Positive to Int on return. Returning a raw Int as Positive
would bypass the explicit constructor and must fail with `lower.type`.
Neither implicit conversion is available to a client. The constructor
body introduces Positive through the explicit wrap rule above.

The self-hosted linker checks known signature arities in every declaration
it resolves, including unused functions. A call to a visible constructor
with the wrong number of arguments produces `call.arity` whether or
not a test calls its enclosing function.

For an ordinary non-generic function with an explicit result, the linker
also checks the body type recorded in the call table. A resolved scalar
cannot introduce a monomorphic opaque alias with a representation. A
client cannot return that alias as a scalar. For a uniquely resolved
tagged variant of a declared union, compare the supplied type arguments
using the variant's own binders. Thus `Ok(0)` cannot supply the success
payload of `Result[P, Int]`. The error variant `Err(0)` supplies only the
second parameter and is valid. A renamed import preserves this check.

A direct reference or field projection can also carry a declared generic
type. When it and the result name the same generic declaration with all
arguments supplied, the linker checks those arguments using the ordinary
expected-type relation. For example, `Slot[Day]` cannot supply
`Slot[Night]` even if the two instantiations have identical fields.
The check descends through `Batch[Slot[Day]]` in a projected field.

These early checks report `lower.type` at the result expression.
Missing type facts, generic functions, methods and conversions
that require contextual inference still depend on lowering. Only
reachable bodies belong in the emitted program. See
[ReturnChecksTest](../../compiler/frontend/tests/frontend/runtime/ReturnChecksTest.terl)
and `make proof-owner-check` for the unused and reachable controls.

`make proof-opaque-check` exercises the successful and rejected cases.
The frontend package tests inspect target identities and result annotations.
Dispatch and representation access alone imply no numeric invariant.
A contract about this constructor says nothing about other introduction
sites, generic aliases, additional overloads or executable preservation.

### Case And Patterns (T-Case, T-ConstructorPattern, T-GuardedArm)

Case expressions typecheck the scrutinee, typecheck every pattern against the
scrutinee type, extend branch environments with pattern bindings, and require a
common result type.

```text
Gamma |- scrutinee : T
Pattern_i : T => Gamma_i                  for every arm i
Gamma, Gamma_i |- guard_i : Bool          when a guard is present
Gamma, Gamma_i |- branch_i : R            for every arm i
residual(T, arms) = empty
------------------------------------------------------------
Gamma |- case scrutinee { arms } : R
```

Constructor patterns require a resolved constructor identity and
arity-compatible field types. A row contributes bindings to its own
guard and result only. [Matching and propagation](calculus/MATCHING.md)
defines pattern typing, selection and the residual domain separately.

For an opaque alias whose representation is a positional tuple, the
defining module may match that tuple in a binding or case. Substitute
the alias arguments before assigning the component types. A nested
opaque component retains its own declaration and visibility. Access
depends on the resolved module of the alias, even after an import rename.
A client cannot match the hidden tuple through an identically shaped
local declaration.

The self-hosted frontend first matches the opaque declaration tag and
then matches the tuple stored in its single payload. The inner pattern
must match the tuple width. A guarded arm leaves the residual domain
unchanged. [TupleUnionTest](../../compiler/frontend/tests/frontend/runtime/TupleUnionTest.terl)
exercises owner access, client rejection, substitution and coverage.

Cases over open scalar types (`Int`, `Float`, `String`, and `Atom`) require an
unguarded covering arm, such as `_ -> fallback` or `other -> fallback(other)`.
A literal pattern covers only its matching value; its position as the final arm
does not make it a default. A guarded wildcard or binding does not establish
exhaustiveness. Type aliases retain the coverage requirements of their underlying
type. Missing open-scalar coverage is a compile error with a catch-all diagnostic.

Finite types, including `Bool` and closed unions, retain their existing coverage
checks and need no catch-all when all alternatives are covered. Native lowering
must preserve every remaining pattern predicate even when typechecking has
already established coverage; an unmatched lower-level input must fail rather
than evaluate an unrelated arm.

### Conditional Expressions

An `if` expression must end with exactly one unconditional arm written
`_ -> fallback`. Each preceding guard must have type Bool. An ordinary
`true` guard still requires a final wildcard. The wildcard belongs only
in the final guard position. All arm results must agree on a common type.

Linking rejects a missing or misplaced fallback with `lower.condition`
even in an unused function. A missing fallback points at the conditional
and an early wildcard points at that guard. Lowering checks guard types
and arm results. A rejected program yields no image.
The VM evaluates guards in source order and evaluates only the first
selected body. If all Boolean guards are false, it evaluates the fallback.
There is no run-time exhaustion case for a checked conditional.

### Refutable Bindings (T-RefutableBinding)

A bare `Pattern <- value; continuation` returns the unmatched value on failure.
Its result type joins the continuation type with the possible failure types,
excluding variants fully covered by the success pattern. Thus unguarded
`Ok(value) <- input` can map `Result[A, E]` to `Result[B, E]`: only `Err[E]`
propagates. The same rule applies to `Some(value)` and to consecutive bindings.

Restricted payload patterns can reject success values too, so those
values remain possible failures. A bare binding has no `where` guard.
An explicit `when` tests its fallback arms, including their guards,
against the first unmatched value. An irrefutable binding has no failure result.
When a propagated tagged value crosses a different enclosing result layout,
native lowering preserves its tag and payload fields in the destination layout
without re-running user constructor code.

The self-hosted frontend uses the same `GUARD` operation for a refutable
bare pattern and a `when` block. The implicit fallback captures the
unmatched subject and reads that slot once. For the supported tagged
sums, only complete alternatives can be removed from the propagated type.
An ordinary `let` still requires an irrefutable binding. See the [binding
and guard controls](calculus/MATCHING.md#executable-controls).

### Arrays and width parameters (K-ConstWidth, T-Array, T-ArrayRead)

For the built-in `Array[N, T]`, require a nonnegative literal width or
an in-scope `const N: Int` binder and a well-formed element type. A width
is distinct from a type variable. Two rigid widths are equal only when
they refer to the same binder. Instantiate all occurrences consistently,
including the result. A literal with n elements of T has type
`Array[n, T]`. A read requires an Int index and returns T when in bounds.
Reject a known negative position or a position at least the known length.
A dynamic read can fail with `exec.index`. The [array rules](calculus/EXTENSIONS.md#arrays-and-widths)
give the scope of constant evaluation and name resolution.

### Traits And Constraints

Trait and constraint forms are checked as qualified typing obligations.

```text
Gamma |- receiver : T
Constraints prove T implements Trait
Trait.method : (T, A...) -> R
-----------------------------------
Gamma; Constraints |- receiver.method(A...) : R
```

The compiler may use dictionaries, method tables, direct calls, or native
lowering later; those are backend decisions and must not change the source
typing judgment.

### Implication Evidence

Implication constraints are compiler-proven facts in `Constraints`. The compiler
checks them during type inference.

```text
Constraints prove T => Shape
Gamma(x) = T
Shape contains field name : String
---------------------------------
Gamma; Constraints |- x.name : String
```

The compiler must fail closed. If no explicit evidence proves the implication,
the program is rejected with `unproven_implication`. If multiple incompatible
evidence sources match, the program is rejected with `ambiguous_implication`.
If evidence is used outside the generic function, receiver method, impl, or
type declaration scope that introduced it, the program is rejected with
`implication_scope_error`. Runtime `where` guards do not introduce implication
evidence.

Valid implication evidence sources are:

- built-in core rules;
- explicit user declarations;
- generated binding manifests;
- shape definitions with guards;
- concrete closed types;
- already-proven trait/type facts.

Ad hoc name matching is not evidence. Accepted evidence must preserve
provenance so diagnostics, CoreIR metadata and backend validation can
explain why the implication is valid. Evidence is confined to its lexical
scope and must respect field visibility. It does not convert values or change
the result type selected by control flow.

## CoreIR Preservation

For every accepted core form:

```text
If source parses under EBNF,
and source typechecks under this spec,
and target/capability validation succeeds,
then emitted CoreIR is well typed.
```

Every CoreIR-facing form must be classified in the machine-readable index as
one of:

- `core-subset`
- `proof-model-required`
- `runtime-boundary`
- `artifact-only`

Every row must name an executable gate. The `core-subset` classification
records membership in the structural subset accepted by the CoreV0 profile.
It makes no claim about a checked derivation or a soundness theorem.

## Initial Enforced Scope

The first enforced scope is intentionally small:

- integer literals;
- string/binary literals;
- local variables;
- tuple expressions;
- homogeneous list expressions;
- named calls;
- case expressions;
- constructor patterns;
- trait-target calls;
- type parameters.

New language or CoreIR forms may expand this list, but they must update the
machine-readable index and pass `make core-typing-spec-check`.
