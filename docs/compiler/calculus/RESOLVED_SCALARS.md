# Resolved scalar expressions

`make proof-correspondence-check` compares one nullary Boolean test at a
time. The input is a successfully linked package and its freshly lowered
test image. The [source judgment](../../../compiler/proof/src/verification/Scalar.terl)
reads the syntax arena, reference edges and value types. The
[comparison](../../../compiler/proof/src/verification/Correspondence.terl)
then inspects the decoded instructions and executes the original entry.

## Context and scope

Fix a compilation, module and enclosing function. A declaration's identity
is its arena index within that triple. A plain let uses the index of the
`LET_BINDING` node. A use has its own index. The frontend records the edge
from use to declaration in `Package.calls[m].references`. The VM uses
local slots. Stability of these numbers across compilations is unnecessary.

In the [core judgment](../TERLAN_CORE_TYPING_SPEC.md#typing-judgment)
keep Δ, Κ and C fixed. There are no type parameters, capabilities or
external calls in this fragment. Γ maps live declaration identities to
`Int` or `Bool`. The runtime environment ρ agrees with Γ when every such
identity has a value of its declared type. R is a stack of lexical frames.
Each frame maps distinct symbols to declarations. Lookup starts in the
innermost frame. A spelling can be reused in a child frame. Leaving the
child restores its parent even if the VM still holds an unused slot.

Each let initializer uses the incoming environment. Only after it succeeds
does the rest of the sequence see the extension. Function parameters and
the outer sequence share a region under the [binding contract](../TERLAN_BINDING_IDENTITIES.md).
The executable fragment has no parameters. A separate rejected fixture
exercises the parameter rule.

## Typing and evaluation

The notation `R, Γ ⊢ e : T` suppresses the other fixed contexts. The
following rules use exact scalar equality throughout. They admit no
representation conversions.

| Rule | Premises and conclusion |
|---|---|
| T-IntLiteral | A representable integer literal has type Int. Int ranges from −2⁶³ through 2⁶³−1. The scalar reader currently accepts unsigned token spellings in range. |
| T-BoolLiteral | `true` and `false` have type Bool. |
| T-Var | Resolve a symbol to its nearest declaration d. Require the recorded reference edge and the declaration and use types to agree with Γ(d). The result is Γ(d). |
| T-Let | Require a fresh name in the current frame and initializer type A. Check the continuation under R extended by d and Γ[d ↦ A]. Its type is the type of the sequence. |
| T-Equal | Both operands have the same scalar type. The result is Bool. |
| T-Less | Both operands of `<` have type Int. Compare by signed order and return Bool. |
| T-And | Both operands have type Bool. The result is Bool. |
| T-Div | Both operands have type Int. The result is Int on success. |
| T-If | Check every guard at Bool, require a final wildcard and check every arm at the same result type. Each arm has its own scope. The conditional has that result type. |

A configuration has a current expression, ρ and a continuation. A let
frame retains the incoming ρ and remaining sequence while the initializer
runs. A branch frame retains ρ during guard selection and restores it
when the selected body returns. A binary frame first evaluates the left
operand. Equality, signed comparison and division then evaluate the right operand.
False on the left of `and` returns false immediately. A conditional tries
guards in order, evaluates only the first selected body and otherwise
uses the wildcard.

A value or an arithmetic failure at a particular expression is terminal.
Integer division truncates toward zero and fails at a zero divisor or
the minimum integer divided by −1. Failures propagate only from evaluated
operands. The source judgment computes hypothetical outcomes for both
sides of pure choices while checking their types. It selects only the
reachable outcome. A partial conditional fails checking with
`lower.condition`. An unrecognized form, missing evidence, VM resource
trap, timeout or stuck configuration gives no comparison. The fragment
has no recursion. This says nothing about termination of general programs.

## Worked derivation

[ScopeTest](../../../compiler/proof/fixtures/ScopeTest.terl) first binds
`x = 7`. It binds `y` to the result of a conditional whose first arm
evaluates `(let x = 11; x)`. The final expression is
`y == 11 and x == 7`. The numbers below are an example trace. The test
obtains the identities from each fresh package.

| Point | R, outer to inner | Γ and ρ | Example lowering |
|---|---|---|---|
| After the first let | x ↦ a | a has Int value 7 | STORE 11 |
| Inside the first arm | x ↦ a / x ↦ b | a = 7, b = 11, both Int | STORE 16, read 17 → 16 |
| After arm exit | x ↦ a | a = 7, branch value 11 | CHOICE 24 selects group 19 |
| After the second let | x ↦ a, y ↦ c | a = 7, c = 11, both Int | STORE 25, reads 26 → 25 and 29 → 11 |

1. T-IntLiteral gives `7 : Int`. T-Let extends the outer Γ with a.
2. T-BoolLiteral gives `true : Bool`. In its child region T-IntLiteral and
   T-Let introduce b. T-Var selects b for the inner use. Its value is 11.
3. The other arm gives `0 : Int`. T-If joins the arms at Int. The second
   outer T-Let introduces c after restoring the outer frame.
4. T-Var selects c and a for the final reads. T-IntLiteral types 11 and 7.
   T-Equal gives two Boolean comparisons, both true. T-And gives Bool and
   evaluation returns true.

[LocalBindings.insert](../../../compiler/frontend/src/frontend/typing/LocalBindings.terl)
rejects a second declaration in the same frame at its second token.
[Calls.reference](../../../compiler/frontend/src/frontend/typing/Calls.terl)
records the selected slot. [Lowering.binary_operands](../../../compiler/frontend/src/frontend/lowering/Lowering.terl)
can combine a local read, a literal and a comparison into `LOCAL_LITERAL`.
Here instructions 28 and 31 read slots 25 and 11. The source use IDs
remain available in the linked table even though the separate read
instructions are absent.

## What the comparison establishes

[Artifact.test_image](../../../compiler/proof/src/verification/Artifact.terl)
requires exact equality with the new encoding before decoding the supplied
test image. The test driver records producer, VM, checker, source set,
input file and image digests. Both producers run the same checks against
their own images. Each unit has one application module, one function and
at most 128 arena nodes. Unsupported forms yield no comparison.

| Source evidence | Emitted evidence |
|---|---|
| Integer or Boolean token | CONSTANT with the same value and provider |
| Resolved use of d | LOCAL reading d, or the slot operand of the fused comparison |
| Binding d, initializer e | STORE d reading the instruction for e |
| Sequence or group | SEQUENCE with children in source order |
| Ordered guards and results, wildcard | CHOICE with alternating guard and body IDs followed by one fallback |
| Equality, signed less-than, conjunction, division | BINARY with ordered operands, or the supported local and constant fusion for strict operations |

The checker requires agreement on the function, entry, result, instruction
count, spans, operands, operators, providers and ancillary fields. The
test driver changes only isolated programs *after* checking the original
bytes. It re-encodes and decodes each mutation before comparing it.
Three statements are checked separately.

* **Typing.** A replacement read must select a live slot of the same
  type. A permutation must retain each complete Boolean guard and body
  pair exactly once and keep the wildcard last. All bodies already share
  the result type. An edited fused integer literal must remain an integer.
  Other changes outside the relation yield no comparison.
* **Edges.** A comparison records the source use, consuming instruction
  and old and new slots, the choice and first changed input, or the
  fused operator site and both integer literals. Any such difference fails `agrees`. A consistent rename preserves the graph under
  the bijection induced by matching the two structural traversals.
* **Observations.** The source result must equal the result of executing
  the entry. An arithmetic failure must have the same kind and site.
  Source steps and VM steps can differ, especially after fusion.

In [PriorityTest](../../../compiler/proof/fixtures/PriorityTest.terl)
two guards are true. The value 7 wins over 9 and the failing wildcard
is never evaluated. Swapping the arms changes the Boolean result. When
both guards are false the VM reports `exec.arithmetic` at `1 div 0`.
Reversal still fails the edge check in that case, even with identical
failures. [LazyTest](../../../compiler/proof/fixtures/LazyTest.terl)
checks the analogous short circuit for `and`.

The [gate](../../../compiler/proof/correspondence.sh) also checks the
following first unsatisfied premises in [rejected fixtures](../../../tests/fixtures/proof).
The diagnostic is an observation of the current implementation.

| Fixture | Failed premise | Diagnostic |
|---|---|---|
| DuplicateLocal, DuplicateParameter | Freshness in the current region | `binding.same_region` |
| EscapedLocal | T-Var has no visible declaration | `lower.type` on the enclosing comparison |
| WrongOperand | T-And needs a Boolean left operand | `lower.type` |
| MixedResults | T-If requires a common result type | `lower.type` on the fallback |
| WrongGuard | T-If requires a Boolean guard | `lower.condition` |
| MissingFallback | T-If requires a final wildcard | `lower.condition` |

## Validating local and literal fusion

`make proof-fusion-check` exercises
[Lowering.binary_operands](../../../compiler/frontend/src/frontend/lowering/Lowering.terl)
on both self-hosted paths. This production pass excludes short-circuit
operators. It requires a constant right operand with a recognized
primitive matching the typed left operand and the right provider.
[Emission.local_read](../../../compiler/frontend/src/frontend/lowering/Emission.terl)
requires a reference node and a LOCAL instruction with exactly one slot.
The pass consumes both leaves and embeds the slot, operator and constant
in LOCAL_LITERAL at the original operation's source range.

The [checker](../../../compiler/proof/src/verification/Fusion.terl)
covers strict integer `==`, `<` and `div` in the scalar fragment.
The entry has no effects or external calls. Under environment agreement
the local read succeeds with ρ(d). Evaluating an integer literal yields n
without changing ρ. Both forms apply the same operator to ρ(d) and n in
that order. They therefore return the same value or report the same
specified division failure at the operator. A surrounding branch still
decides whether the operation runs. The argument assumes adequate
resources. The instruction counts and fuel costs can differ.

For every fused instruction, the checker starts the real body walk
and stops immediately before the operation. `BodySession.emitted` exposes
the instruction and its primitive at a single slot. The two leaves must
exist and the result must be absent. Advancing one arena node must consume
both leaves and produce the expected instruction. Finishing that walk must
reproduce the entire decoded function. An empty set of transitions cannot
establish that the pass ran.

For an independent execution the checker restores the two observed leaves
at their original IDs, replaces each fused operation by a BINARY consuming
them, and encodes and decodes that program. This constructed reference
adds two instructions per fusion. The checker requires the resolved source,
the production image and the reference to agree on the Boolean result or
the arithmetic failure site. Only the production image is compiler output.

[BoundaryTest](../../../compiler/proof/fixtures/BoundaryTest.terl) emits
three fusions. With input 1 the guard `x < 1` is false and `x == 1`
succeeds. The test driver also builds a copy with input 0. The guard then
selects `x div 0`. These are closed programs with different local initializers.

| Isolated change in the decoded program | Input 1 | Input 0 |
|---|---|---|
| Original | true | arithmetic failure |
| Guard constant 1 to 2 | arithmetic failure | same failure |
| Divisor 0 to 1 | true | true |
| Equality constant 1 to 2 | false | same failure |

Every change preserves types and fails the literal check, even on an
unselected path. [ScopeTest](../../../compiler/proof/fixtures/ScopeTest.terl)
also checks two different slots. LazyTest exercises the no-fusion case.
The result is executable evidence on those artifacts and a written local
argument. Whole-program optimization correctness, native code and
preservation of resource exhaustion remain outside the claim.

## Rule inventory and evidence levels

The [index](../type_spec/terlan_core_typing_spec.toml) uses `core-subset`
for structural CoreV0 membership. `proof-model-required` leaves the
modeling obligation open. For example, the VariableReference row points
to `formal-cli-phase-contract-gate` in [cli.mk](../../../crates/terlan/cli.mk).
Its `run_phase_contract_fixtures_match_golden` [test](../../../crates/terlan/src/tests/mod.rs)
compares resolution, diagnostics and CoreIR snapshots. The
[identity fixture](../../../tests/fixtures/phase_contract/phase_core_identity.terl)
and [golden](../../../tests/fixtures/phase_contract/phase_core_identity.core.golden)
pair the function parameter X and its reference. This describes the
indexed assertion. The self-hosted evidence here comes from the separate
gate and changed-edge controls above.

| Rule and grammar production | Premises and conclusion | Self-hosted evidence and limit |
|---|---|---|
| T-Var, Binding | Nearest visible d with Γ(d) = T gives a reference of type T | `Calls.reference`, typed use and declaration, ordinary and folded reads. A same-type swap fails. |
| T-Call, FunCallSuffix | Resolve a visible, applicable declaration. Check the arguments and instantiate its result. | `Calls.application`, `CallLowering` and [opaque dispatch](../TERLAN_CORE_TYPING_SPEC.md#monomorphic-opaque-construction-t-opaqueconstructor). Positive passes and wrong arity fails. General calls remain outside the scalar relation. |
| T-Case, CaseExpr | Type the scrutinee and each arm under its pattern assumptions. Join results and check coverage. | `Lowering.match_expression` and `Patterns.exhaustive`. Only the separate [Positive client](../../../tests/language/opaque_admission/src/admission/PositiveTest.terl) exercises Ok and Err here. |
| T-ConstructorPattern, ConstructorPattern | Resolve the nominal constructor of the subject, check arity and payload patterns, extend Γ on success. | `PatternTypes.assign` and `Patterns.plan`. The Positive client binds both payloads. No general pattern simulation is claimed. |

These are specification rules, a written derivation and executable
regressions. They assume a correct parser, arena, integer token reader,
typed package, encoder, decoder and execution model. The scalar checks
supply neither a checked logical derivation nor a universal preservation,
progress or simulation theorem. The [constructor argument](../../../compiler/proof/README.md)
has its own stated scope and assumptions.
