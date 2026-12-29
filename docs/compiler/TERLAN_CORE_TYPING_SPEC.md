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

Named calls resolve to a function signature before CoreIR lowering.

```text
Gamma(f) = (T1, ..., Tn) -> R
Gamma |- a1 : T1 ... Gamma |- an : Tn
-------------------------------------
Gamma |- f(a1, ..., an) : R
```

Remote, scoped, receiver-method, and trait-target calls must preserve their
resolved identity and capability/effect metadata. Calls outside the structural
CoreV0 subset remain `proof-model-required` in the machine-readable index.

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
not a test calls its enclosing function. Return compatibility is still
checked during lowering, so exercise each return path from an entry point.
Only reachable bodies belong in the emitted program.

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

The self-hosted compiler rejects a missing or misplaced fallback with
`lower.condition` before execution. It emits no image for that program.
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
