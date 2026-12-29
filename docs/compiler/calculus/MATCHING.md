# Matching, propagation and opaque calls

The [core rules](../TERLAN_CORE_TYPING_SPEC.md#case-and-patterns-t-case-t-constructorpattern-t-guardedarm)
use three different judgments. Here the scrutinee has a known type in a
finite tree of positional products, nominal sums, Int and Bool. Fix Δ and
one instantiation of its type parameters. A tag is the pair of defining
module and declaration, independent of source spelling. Every product
has a fixed arity. Every sum lists distinct alternatives. Its alternatives
specify the ordered payload types.

## Patterns

Write `P : A ⇒ B` when P extends a fresh arm region by the finite
declaration-to-type map B. Match a value of A with `P ▷ v ⇓ b` for a
successful value map b or `P ▷ v ⇓ miss` for a mismatch.

| Pattern | Formation and extension B | Matching |
|---|---|---|
| Wildcard | Any A, empty B | Succeed with no captures |
| Capture d | Fresh d, B = {d ↦ A} | Bind d to the entire value |
| Literal k | Same scalar type, empty B | Succeed exactly on k |
| Tuple | One subpattern of the appropriate type per position | Test the fields of the tuple in order |
| Constructor K | K belongs to A. Instantiate its parameter types and check one subpattern per field | Require the tag of K, then test its payload in order |

For both product rules combine the B maps only when capture names and
identities are disjoint within this region. A child region can hide an
outer spelling. A match commits the union of the b maps only after every
field succeeds. The VM's [Pattern.bind](../../../compiler/vm/src/vm/executable/Pattern.terl)
retains the original map on failure. A source tag unrelated to A and a
wrong field count fail pattern typing before matching.

## Coverage and selection

Let D(A) be the set of canonical values of A. Define the denotation of a
pattern by structural recursion. A capture or wildcard denotes D(A).
A literal denotes one value. A tuple denotes the Cartesian product of its
field denotations. A constructor injects the product into its own tag.
Keep correlations within each row. For instance `{true, true}` and
`{false, false}` leave the two mixed pairs uncovered even though each
column separately mentions both Booleans.

Start R₀ = D(A). For each unguarded row subtract its entire denotation
from R. For each guarded row retain R unchanged, even for a syntactically
true predicate. The result over-approximates the values that can reach the
end. A checked case needs an empty residual. For open scalars the compiler
requires an unguarded binder or wildcard. For products and closed sums it
can use the conservative row checks in
[Patterns.exhaustive](../../../compiler/frontend/src/frontend/lowering/Patterns.terl).
The calculus specifies a sufficient coverage argument. A conservative
implementation can reject additional programs.

Evaluate the subject once, retaining v and the incoming environment.
Try rows in source order. On mismatch use the next row with the saved pair.
On a successful match extend the environment for the guard. If it returns
false restore the saved pair and continue. If true or absent evaluate the
body under the extension and restore the outer environment on return.
A failure in an evaluated guard propagates. It does not choose a later row.

[PatternTest](../../../compiler/calculus/fixtures/PatternTest.terl) makes
scope restoration observable. The second row reads the outer n = 9.

| Subject | First row | Selected result |
|---|---|---|
| `Ok({1, 21})` | n = 1, x = 21, guard true | x = 21 |
| `Ok({0, 3})` | n = 0, x = 3, guard false | outer n = 9 |
| `Err(49)` | wrong tag | e = 49 |

The first row leaves both alternatives in the coverage obligation.
The second removes all Ok values and the third removes all Err values.
Deleting either unguarded row therefore loses coverage.

## Refutable sequences

T-RefutableBinding checks `P <- e; k` in a sequence with result R.
Require `e : A` and `P : A ⇒ B`. Check k under Γ extended by B at R.
For every v in D(A) outside the denotation of P require that v already
inhabits R with its original tag and fields. In this fragment the allowed
inclusions are equality and injection of an existing variant into a
declared sum with exactly compatible arguments. This rule can check
against an expected R without inferring a principal union.

* For `Ok(x) <- v` at `Result[Int, Int]` the residual is `Err[Int]`.
  Returning `Ok(x > 0)` at `Result[Bool, Int]` is safe.
* For `Ok(3) <- v` the residual includes `Ok(5)`. An output that admits
  only Boolean successes is unsafe. At the original result type a
  mismatch returns `Ok(5)` unchanged.
* A total pattern has an empty residual. An ordinary `let` requires this
  property and the frontend's supported irrefutable binding shape.

The sequence frame retains its original environment while e runs. On a
match enter k under the capture extension. On failure deliver v to the
continuation of the **whole sequence**. In a chain, later subjects and
the final expression do not run after the first mismatch. For an explicit
`when` the same first failing v is instead matched by the ordered fallback
arms under the environment from before the block. Each subject's residual
must be covered by those arms. Earlier successful bindings are available
to subsequent subjects and to the success continuation only.

[Lowering.bind_pattern](../../../compiler/frontend/src/frontend/lowering/Lowering.terl)
uses STORE for supported irrefutable products. A refutable binding emits
one GUARD clause referencing the original RHS. Its implicit fallback
captures the mismatching value in the binding node's own slot and uses
one generated LOCAL. No expression re-evaluates the source.
`returns` asks `Patterns.propagates` about the final sequence type.
It checks the whole subject first, then totality, then each instantiated
alternative that the pattern leaves possible. A partial payload retains
the whole alternative for this conservative check.
[Machine](../../../compiler/vm/src/vm/runtime/Machine.terl) saves the
sequence continuation and locals on entry to GUARD. A failed Clause
restores the saved locals before dispatching the current value.

## Opaque calls

Fix the unique monomorphic declarations and constructor context in
[T-OpaqueConstructor](../TERLAN_CORE_TYPING_SPEC.md#monomorphic-opaque-construction-t-opaqueconstructor).
Use `P` for the alias, D for the owner and k for the sole constructor clause.
The parameter of k has type Int. A named call requires the selected
visible signature, exact arity, arguments of the declared types and the
declared result. Arguments evaluate left to right. Enter the body with
its own parameter environment and module. On return restore the caller.

**Dispatch lemma.** For an unshadowed P in this fragment, normal lookup
first identifies the linked declaration group. In D inside k, the same
name selects the alias operation. Its single Int argument gives `wrap_P(n)`
of type P, so the success injection has type `Result[P, Int]`. Everywhere
else where k is visible, the group selects k. The arity and argument
checks apply to that signature. Their failure cannot change the selected
group. These cases are disjoint and exhaustive under uniqueness and the
one-clause assumption. A longer overload set needs a separate argument.

| Site | Result of the derivation | Executable observation |
|---|---|---|
| `Ok(Positive(value))` in k | T-Var, T-OpaqueWrap, success injection | Inner CONSTRUCT targets P and outer CONSTRUCT targets Ok |
| `Positive(value)` in `admit` and the client | T-Var, T-OpaqueCall | Direct call to k returning the whole Result |
| Wrong arity outside k | Missing argument-count premise | `call.arity` even if the alias alone could accept the argument |
| Return n of type Int as P | No implicit introduction in this fragment | Reachable owner and client both give `lower.type` |
| Return P as Int | Only D may apply `project_P(wrap_P(n)) = n` | Owner PROJECT at field zero, client `lower.type` |

The VM represents this wrapper by a tagged payload. An optimizing backend
could erase it only under a relation pairing `wrap_P(n)` with the
representation of n at the **known** type P and preserving projection,
constructor distinctions and all observations. Erasure does not grant
clients a source conversion.

In the admitted owner grammar, introduction consists of the inner wrap.
Parameters, copies, forwarding calls, pattern captures and projections
transport or expose existing values. A new constant, another declaration,
a different wrapper site, an import producing P, deserialization or a
native producer requires separate admission. The [owner inventory](../../../compiler/proof/README.md#checking-the-owner-module)
checks a restricted grammar including otherwise unreachable declarations.
The [positive payload check](../../../compiler/proof/README.md#claim)
is a distinct arithmetic obligation on one constructor. A well-typed
`wrap_P(0)` would still have type P.

## Executable controls

Run `make calculus-check`. [Matching](../../../compiler/calculus/src/calculus/Matching.terl)
reads the actual arm order, owner pairs, capture and reference edges,
guard and fallback instructions. Replacing `>` with `>=` selects 3
instead of 9. Redirecting the implicit fallback to the spare parameter
returns `Err(83)` instead of `Err(37)`. Each edited image must decode,
fail the structural comparison and produce a false Boolean result.
[Negative fixtures](../../../tests/fixtures/calculus) distinguish
coverage, tag, arity, scope, residual and irrefutability failures.
[Opaque probes](../../../compiler/frontend/scripts/opaque.sh) exercise
owner and client return paths. [Introductions](../../../compiler/proof/src/verification/Introductions.terl)
checks the forwarders and [Constructor](../../../compiler/proof/src/verification/Constructor.terl)
checks the successful construction sites. These checks are specific to
the selected packages and images.
