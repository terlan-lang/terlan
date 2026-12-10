# Terlan Core Typing Spec

This document is the human-readable typing contract for the Terlan core
language accepted into typed CoreIR. The canonical syntax remains
`docs/grammar/TERLAN_SYNTAX_SPEC.ebnf`; this document defines what selected
forms mean after name resolution and typechecking.

The machine-readable companion index is
`docs/compiler/type_spec/terlan_core_typing_spec.toml`.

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

String literals currently lower into the Lean-covered binary/string runtime
payload subset and remain source-level `String` in production CoreIR where the
compiler preserves that distinction.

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
resolved identity and capability/effect metadata. Forms not yet in the Lean
covered subset remain `proof-model-required` in the machine-readable index.

### Case And Patterns

Case expressions typecheck the scrutinee, typecheck every pattern against the
scrutinee type, extend branch environments with pattern bindings, and require a
common result type.

```text
Gamma |- scrutinee : T
Pattern_i : T => Gamma_i
Gamma, Gamma_i |- branch_i : R
--------------------------------
Gamma |- case scrutinee { Pattern_i -> branch_i } : R
```

Constructor patterns require a resolved constructor identity and arity-compatible
field types.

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

An `if` evaluates Boolean conditions in source order and returns the first
selected arm. `_ -> fallback` is the canonical spelling of its final
unconditional arm. Both compiler implementations normalize this clause-head
wildcard to a true condition; `_` does not become a general value expression.

The formatter also canonicalizes a final `true ->` condition to `_ ->`, while
preserving earlier Boolean conditions and Boolean patterns in `case` arms.
Partial conditionals remain supported: if no condition selects an arm, execution
fails with `if_clause`. Formatting never inserts a missing fallback.

### Refutable Bindings

A bare `Pattern <- value; continuation` returns the unmatched value on failure.
Its result type joins the continuation type with the possible failure types,
excluding variants fully covered by the success pattern. Thus unguarded
`Ok(value) <- input` can map `Result[A, E]` to `Result[B, E]`: only `Err[E]`
propagates. The same rule applies to `Some(value)` and to consecutive bindings.

Guards and restricted payload patterns can reject success values too, so those
values remain possible failures. An irrefutable binding has no failure result.
When a propagated tagged value crosses a different enclosing result layout,
native lowering preserves its tag and payload fields in the destination layout
without re-running user constructor code.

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

Implication constraints are compiler-proven facts in `Constraints`. They are
not runtime operators, conversions, generators, or macros.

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
provenance so diagnostics, CoreIR metadata, backend validation, and future Lean
proof obligations can explain why the implication is valid.

The executable Lean family
`proofs/lean/Terlan/Type/ShapeImplication.lean` models closed, visibility-aware
structural evidence. It proves evidence well-formedness, required-field
projection, fail-closed rejection, provenance preservation, private/public
field separation, lexical evidence confinement, and identity-preserving
non-conversion semantics. Its scoped evaluation model also proves that
introducing implication evidence preserves exact function and branch results;
evidence cannot change a value or the result type selected by ordinary control
flow.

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

- `lean-covered`
- `proof-model-required`
- `runtime-boundary`
- `artifact-only`

`lean-covered` rows must name a Lean anchor that appears in the Lean
conformance documentation or Lean source tree. Other rows must name the gate
that keeps the boundary explicit.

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
