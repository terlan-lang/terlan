# Std Core Internals

This directory owns target-neutral core types, traits, and primitives. These
modules define the smallest shared language surface that every supported target
must preserve.

## Responsibilities

- Define portable primitive and algebraic core types.
- Provide core traits such as equality, ordering, error, parsing, and showing.
- Keep backend primitive operation calls explicit and audited.
- Avoid target-specific behavior in portable APIs.

## Public Surface

- Primitive/core value modules: `Bool`, `Int`, `Float`, `String`,
  `Object`, and `Unit`.
- Algebraic modules: `Option`, `Result`, `Ordering`, `Effect`,
  `GuardResult`, and `Task`.
- Trait modules: `Equal`, error, parse/show-related contracts, and ordering
  contracts.
- `BACKEND_PRIMITIVE_CALLS.tsv`: audited primitive backend call surface.

## Core Model

Core modules describe behavior that should be valid across JavaScript,
direct-AOT VM execution, and future targets. Backends may use different runtime
representations, but Terlan source sees stable module names, receiver methods,
constructors, and traits.

The main flow is:

1. Source uses implicitly available core types or explicitly imports core
   modules.
2. Type checking validates the core operation shape.
3. The selected backend lowers to its own primitive representation.

Library functions with Terlan bodies must execute those bodies through ordinary
function resolution. In particular, `Bool.equal`, `Bool.compare`,
`Bool.to_string`, and `Bool.from_string` are source-owned functions, not
compiler substitutions. The language conversions `Bool(text)` and
`String(value)` still have primitive lowering; this migration does not claim to
have removed that separate conversion machinery.

String traversal, search, splitting, replacement, trimming and case conversion
run in Terlan. `length()`, `characters()`, `codepoints()` and `reverse()` operate
on Unicode scalars. `byte_size()`, `utf8_byte_at()` and `utf8_slice()` use byte
offsets. Case conversion follows Unicode 17.0.0 default mappings, including
expansions and context-sensitive Greek sigma. It is locale-independent.

`Float.floor()`, `ceil()`, `trunc()` and `round()` operate directly on finite
binary64 values. `round()` takes exact halfway cases away from zero.
Use `checked_exp()` or `checked_expm1()` to handle `FloatOverflow` as a result.

`Float.pi` and `Float.tau` return their source-defined constants through ordinary
calls. JavaScript links reachable library bodies as private functions; it does
not replace the migrated methods with backend implementations.

Important invariants:

- Core APIs are target-neutral.
- Target-native strings, arrays, or promises live outside `std.core`.
- Backend primitive calls must stay listed and checked.

## Integration Points

- Every std module may depend on `std.core`.
- `terlan_typeck`: owns trait and type validation.
- Backend crates: own primitive lowering per target.

## Edge Cases

- `Unit` is both a type and value, not a nullary constructor call.
- Declare a singleton with `pub type Ready.`, a payload with `pub type First(pair: Proof).` or an exact external spelling with `pub const SameOrigin = "same-origin".`
  Dynamic input should stay as `String` or map through a finite checked table.
- Core string behavior is UTF-8 source behavior, even when targets represent
  strings differently.

## Types And Interfaces

`Option[T]`
: Optional value type.

`Result[T, E]`
: Success or error result type.

`Effect[T]`
: Composable effect-description value with completed, mapped, flat-mapped,
  failed, and cooperatively cancelled forms executed at the VM boundary.

`GuardResult`
: Trait contract mapping a deferred guard result to its unary lift container.
  Boolean and completed guard results stay pure; registered effect descriptors
  lift the whole comprehension and execute serially through the VM scheduler.

`Object[V]`
: Dynamic string-keyed object type backed by `Map[String, V]`.

`Equal[T]`
: Equality trait used by core and collection APIs.

## Testing Notes

- Positive tests live beside modules as `std/core/*Test.terl`.
- Primitive backend call drift is checked by stdlib validation.
- Core behavior should be covered before adding target-specific adapters.
