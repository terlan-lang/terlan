# Terlan receivers and type inference

Five proposals for language review · 0.0.11 planning

The common rule is to declare each independent choice once. A reader should be able
to find the owner in the implementation, the operation in its contract, and the
source of each inferred type in the surrounding code.

These are proposals. Examples marked **proposed** describe the intended surface.
The [release roadmap](../roadmap/ROADMAP_0_0_11.md) owns release acceptance.
The [grammar](../grammar/TERLAN_SYNTAX_SPEC.ebnf) owns accepted syntax.

| Proposal | Decision | Scope |
| --- | --- | --- |
| 1 | Bind `Self` to the implementation target | Trait resolution and interfaces |
| 2 | Give each standard operation a canonical call form | Standard library and tooling |
| 3 | Resolve union arguments using the selected contract | Type checking and lowering |
| 4 | Omit repeated types when the contract determines them | Declarations, callers and editor actions |
| 5 | Require a distinct semantic reason for new syntax | Language evolution and grammar tests |

## 1. Bind Self to the implementation target

**Decision.** A trait can refer to its implementing type as `Self`. A named
receiver still tells the reader which value the method acts on. A trait bound
such as `[T: Validate]` binds the same type to `T` throughout that use.

**Proposed**

```terlan
pub struct Interval {
    low: Int,
    high: Int,
}.

pub trait Validate {
    (value: Self) validate(): Bool.
}.

pub impl Validate for Interval {
    (value: Self) validate(): Bool ->
        value.low <= value.high.
}.

pub valid(value: Validate): Bool ->
    value.validate().
```

The helper uses an existing Terlan feature. A direct trait parameter lets the
compiler infer the concrete implementation and specialize the call. A caller
with an interval can simply write `interval.validate()`. The proposed change
above concerns the trait and implementation declarations.

The implementation chooses `Interval` once. The receiver, another parameter
of type `Self`, and a nested result such as `Result[Self, Failure]` all refer to
that exact type. For `Container[T]` the whole application is the owner. A
default method may use the trait's guarantees. Only a concrete implementation
can rely on the owner's fields and accessible constructors.

Keep independent parameters. For example, the current
[`ToMap[Source, K, V]`](../../std/collections/Map.terl) could become
`ToMap[K, V]` after auditing its uses. A conversion from one type to another
still needs its destination type. Two values satisfying `Validate` can have
different owners, so conformance alone cannot justify passing one as the
other's `Self`.

**Migration.** Resolve `Self` as a scoped type binder. Store the trait identity,
owner and independent arguments in conformance records. Compare signatures
after substitution, so a concrete `Interval` annotation remains valid. Migrate
each affected declaration, implementation, bound and consumer together.
Invalidate old interfaces and cached selections when public arity changes.
Reject obsolete owner arguments with a suggested edit.

**Acceptance**

- [ ] Execute concrete, applied generic, inherited and default methods through
  direct calls and imported generic bounds.
- [ ] Reject conflicting receivers, a second unrelated owner, shadowing,
  `Self[T]`, use outside the binder and circular `for Self` declarations.
- [ ] Preserve independent cross-type conversions. Confirm that two distinct
  owners with identical storage retain distinct dispatch identities.

## 2. Make std receiver conventions predictable

**Decision.** Choose the call form from the role of the arguments. Give an
operation a receiver when one existing value is its natural subject and the
provider owns the operation. Use a trait when independent providers must
implement the same contract.

| Role | Preferred form | Reason |
| --- | --- | --- |
| Observe a value | `items.length()`, `map.get(key)` | An existing value answers the query |
| Derive a value | `left.concat(right)`, `map.take(key)` | The original remains available |
| Update a local binding | `map.put(key, value)` | The declared `mut` receiver receives the replacement and the call returns `Unit` |
| Construct a value | `Interval(low = 1, high = 3)` | There is no existing interval |
| Combine inputs with no natural owner | A named module function | Argument order should follow the domain |
| Extend a foreign type with a contract | A visible trait implementation | The contract supplies a dispatch identity |

A receiver does not grant field access, ownership or disposal rights. Keep
explicit disposal, effects and failure types visible. Preserve the difference
between [`Map.take` and `Map.remove`](../../std/collections/Map.terl).
For a mutable receiver, evaluate the target once and preserve any previously
saved value. Chaining after a `Unit` result cannot silently reuse the receiver.

**Migration.** Inventory public operations by resolved provider and signature.
Start with core and collections, then IO, generated bindings and first-party
packages. Classify each operation before changing it. Update examples and
completion results with the declaration. Rewrite a qualified call only when
the new expression selects the same provider, preserves argument evaluation
order and satisfies the same ownership rules. Keep genuine free functions.
Remove duplicate forwarding APIs after migrating their consumers. Track any
public removal explicitly in release notes.

**Acceptance**

- [ ] Prove that direct, imported and generic calls select the expected
  provider, including a same-named unrelated provider.
- [ ] Run persistent and mutable collection tests with a saved snapshot, a
  non-writable receiver and a side-effecting argument evaluated once.
- [ ] Test intrinsic identity, error results and disposal on each supported
  backend. Verify generated bindings by regenerating from their source.

## 3. Use context to infer union arguments and trait calls

**Decision.** A freshly constructed union alternative can satisfy a wider
parameter when a unique applicable contract establishes that parameter.
Preserve the alternative's payload constraints until selection finishes.

**Proposed behavior.** Assume a visible `Route[Router, Option[Int]]`
implementation and a generic forwarding method constrained by
`R: Route[R, Input]`. This example uses the current trait arity so it can
serve as a regression before introducing `Self`.

| Expression | Expected outcome |
| --- | --- |
| `router.forward(router, Some(1))` | Select `Input = Option[Int]` |
| `router.forward(router, None)` | Select it only if the remaining evidence uniquely determines the input |
| `router.forward(router, Some("wrong"))` | Report the incompatible payload at the argument |
| `router.forward(router, None)` with viable integer and string options | Report ambiguity and show both candidate types |
| Passing a value already declared as `Option[Int]` | Preserve the same implementation and result |

**Resolution procedure**

1. Fix explicit type arguments, enclosing generic variables and the known
   receiver. Collect ordinary argument evidence, keeping a constructor's
   payload and the identities of its possible enclosing unions.
2. Apply existing visibility, owner and precedence rules. For each eligible
   implementation, check the entire signature with a separate substitution.
   A failed candidate must leave the caller's substitutions untouched.
3. Accept a unique applicable implementation. Keep a generic call abstract
   when its enclosing bound already provides the contract. Never pick an
   owner from the result alone or use registration order as a tie breaker.
4. Carry the selected identity and instantiated result through Core IR,
   specialization, pattern bindings and continuations. Preserve precise
   singleton types in unconstrained expressions. Do not globally widen atoms.

The separate `Unit` regression already passes source checking. It tests step
4. For a method returning `Result[Step[Int], Int]`, the binding below must give
`opening` type `Step[Int]` and its projection type `Int`.

```terlan
when {
    Ok(opening) <- node.open(7, Unit);
    Ok(next) <- node.prepare(opening.current_state())
} else {
    _ -> false
};
next.current_state() == 7.
```

**Acceptance**

- [ ] Exercise every table row in isolation and across module boundaries.
  Reject wrong payloads, ambiguous absent values and contradictions with
  explicit arguments. Reverse implementation order and compare outcomes.
- [ ] Execute the grouped binding with literal `Unit`, integer setup, no setup
  and an ordinary receiver. Require the same projected value in all four
  cases. Reject an incompatible projection.
- [ ] Check the actual providers and their consumers independently. Run the
  native session strategy, member replay and swarm runner tests. Compare cold
  and warm diagnostics, peak memory and inference time on the same inputs.

## 4. Remove redundant declarations without hiding contracts

**Decision.** Keep explicit public parameter and result types. Omit a repeated
generic binder only when an existing declaration already binds the same
variable. At call sites, omit explicit type arguments when inference preserves
the entire selected signature.

For a single parameter that only needs a capability, prefer `value: Validate`.
Use a named generic when it connects positions, for example when a function
must return the same concrete type it received. Two independent parameters
of type `Validate` may have different owners. Keep explicit constraints where
they establish that relationship or express an output-only obligation.

Write a shared type and its bounds once in square brackets. For example,
the following signature guarantees the concrete type is preserved.

```terlan
pub keep[T: Validate](value: T, fallback: T): T ->
    if {
        value.validate() -> value;
        _ -> fallback
    }.
```

A second bound uses `+`, as in `[T: Validate + Show]`. Independent parameters
share the same list. Repeating the binder in a second list is a syntax error.

The [map API](../../std/collections/Map.terl) illustrates the source change.
The receiver already supplies both key and value types.

**Current**

```terlan
pub (map: Map[K, V]) take[K, V](key: K): {Option[V], Map[K, V]}.
```

**Proposed**

```terlan
pub (map: Map[K, V]) take(key: K): {Option[V], Map[K, V]}.
```

Both fragments omit the unchanged intrinsic annotations. The
existing `get` declaration already uses this convention. For
[`List.flat_map`](../../std/collections/List.terl), the receiver supplies the
input element type and the callback introduces an independent result type.
With the owner's declared element parameter `T`, the proposed signature is
`(values: List[T]) flat_map[B](callback: (T) -> List[B]): List[B]`.
Only use the enclosing owner’s declared type parameters when they are in scope.
A type name in a specialized receiver such as `List[Order]` must still resolve
to the declared `Order`. A misspelling must produce an unknown-type error.

**Migration.** Begin with an editor suggestion. Resolve the original and
shortened forms independently and compare owner, generic variable identities,
bounds, effects, ownership, selected call and result. Preserve explicit
arguments that disambiguate overloads, empty collections or opaque types.
If shortening changes public generic arity or argument order, require a
coordinated API migration with downstream tests. Leave recursive signatures,
trait contracts, exports and native boundaries explicit. Offer inferred types
on hover for local bindings and callbacks.

**Acceptance**

- [ ] Compare normalized signatures and emitted interfaces for edits claimed
  to be equivalent. Verify existing explicit calls still select the same
  implementation or identify the change as a breaking migration.
- [ ] Test shadowed names, specialized receivers, nested generics, callback
  output variables and empty collections. Reject missing independent binders.
- [ ] Confirm the editor declines an edit when evidence is incomplete or
  resolution changes. Formatting alone must never remove type evidence.

## 5. Keep one small, executable grammar

**Decision.** Prefer library operations for domain behavior and type-system
rules for relationships between types. A new production should express a
semantic distinction that existing forms cannot represent clearly.

| Request | Proposed home |
| --- | --- |
| Refer to the implementation owner | Resolve `Self` in type position |
| Update a map or derive a replacement | Standard receiver APIs |
| Determine the parent type of `Some(1)` | Contextual type checking |
| Propagate several fallible operations | Existing grouped `when` and `else` |
| Bind an external operation | The existing annotation and bodyless declaration mechanism |
| Add a web route or a database query helper | A package API |

For a proposed syntax change, show a real program, its best expression in
current Terlan, the remaining semantic gap and a conflicting or ambiguous
example. Specify precedence, scope, evaluation order, failure behavior and
diagnostics. Reject syntax whose only benefit is a shorter spelling of an
existing operation when it creates a second competing convention.

**Implementation.** Keep the [EBNF](../grammar/TERLAN_SYNTAX_SPEC.ebnf) as
the sole authored grammar. Use the existing [generated parser
pipeline](../grammar/README.md). Keep semantic checks in resolution and
lowering. Preserve the separate grammar crates so a type-checker edit does
not regenerate the parser.

**Acceptance**

- [ ] For grammar changes, run `make generated-parser-contract-check` and
  `make syntax-parser-check`. Test valid and invalid fragments and complete
  modules with stable diagnostic spans.
- [ ] Parse, format, reparse and compare structure and behavior. Include
  nested `case` in Boolean expressions, grouped bindings and lambdas.
- [ ] Verify ordinary semantic edits reuse generated parser artifacts.
  Measure compiler build time before and after any new grammar dependency.

## Recommended sequence

1. Apply proposal 5 as the review rule immediately.
2. Fix proposal 3 against today's syntax first. It has independent failing
   programs and protects the later migrations.
3. Implement proposal 1 and audit std operations from proposal 2 in parallel.
   Migrate owner-dependent traits once the binder passes imported execution.
4. Apply proposal 4 to proven equivalents. Review any public arity changes
   alongside the affected package releases.

The proposals require no new punctuation. The main cost is preserving type
evidence consistently through imports, inference and native lowering.
