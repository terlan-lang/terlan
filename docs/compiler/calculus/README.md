# The resolved Terlan calculus

Start with the [core typing judgment](../TERLAN_CORE_TYPING_SPEC.md#typing-judgment)
and the [binding contract](../TERLAN_BINDING_IDENTITIES.md). Here a program
is an expanded, resolved term together with its declarations. A typing
derivation justifies a result type. A run can still fail at a specified
operation. A separate comparison checks what particular compiler runs
did with the term.

| Read | Question |
|---|---|
| [Resolved scalars](RESOLVED_SCALARS.md) | Which declaration does each use name, what is its type and which operands run? |
| [Matching and opaque calls](MATCHING.md) | Which values can a pattern miss, what propagates, and which constructor is called? |
| [Safety argument](METATHEORY.md) | Which configurations can a closed, well-typed term reach? |
| [Compiler correspondence](#compiler-correspondence) | Which source observations and binding edges survive lowering? |
| [Bounded extensions](EXTENSIONS.md) | How do capture, type arguments, evidence, arrays and host operations change the argument? |

## Evidence by subject

A checked derivation here means a proof tree accepted by
[the Terlan kernel](../../../std/proof/README.md). A machine-checked
theorem would additionally need a stated relation, hypotheses and an
identified mechanization of that theorem.

| Subject | Specification | Executable regression | Written argument | Checked derivation | Machine-checked theorem |
|---|---|---|---|---|---|
| Structural CoreV0 membership | Rule index | Historical CLI assertions below | None inferred from membership | None | None |
| Lexical lookup, binding, scalar expressions | Resolved scalars | `proof-correspondence-check` | Worked derivation and transition cases | None | None |
| Patterns and mismatch propagation | Matching | `calculus-fragment-check` | Matching, residual and selection cases | None | None |
| Owner wrapping, validating calls and visibility | Core opaque rules | `proof-opaque-check` and `proof-owner-check` | Dispatch lemma and call cases | None | None |
| Positive payload of one admitted constructor | [Artifact contract](../../../compiler/proof/README.md#claim) | `proof-constructor-check` | Restricted path and interpretation argument | Propositional part of each accepted certificate | None for the compiler or integer translation |
| Progress, preservation and determinism | Configuration invariant | Examples exercise individual cases | Induction over the stated fragment | None | None |
| Source and emitted operations | Relations below | Correspondence, fusion and fragment comparisons | Local fusion argument | None | None |
| Extensions | One restricted judgment per family | `calculus-fragment-check` | Additional cases and assumptions by family | None | None |

## Rule inventory and audit

The [index](../type_spec/terlan_core_typing_spec.toml) maps grammar
productions to rule IDs, target operations, a classification and a Make
target. `core-subset` denotes structural membership in the CoreV0 profile.
`proof-model-required` leaves the proof obligation open. A
`runtime-boundary` row adds assumptions about the host. A suffix such as
`FunCallSuffix` gives syntax shared by many operations. Only the resolved
declaration identifies the particular rule. The grammar alone cannot
do so.

The index points to active self-hosted gates. Its older CoreV0 labels
still refer to the restricted structural profile. The historical tests
below explain the limits of those labels. They have no role in running
the current checks.

| Indexed form | Scope of the historical assertion | Self-hosted premise and control |
|---|---|---|
| VariableReference · T-Var | A phase-contract snapshot compared a parameter and its use to a golden file. | [LocalBindings](../../../compiler/frontend/src/frontend/typing/LocalBindings.terl) and [Calls](../../../compiler/frontend/src/frontend/typing/Calls.terl) supply nearest-scope edges. `ScopeTest` selects two distinct x declarations. `DuplicateLocal` violates freshness. |
| NamedCall · T-Call | One local `identity(1)` call with no type arguments. | [CallLowering](../../../compiler/frontend/src/frontend/lowering/CallLowering.terl) needs a unique applicable declaration and compatible arguments. `ArrayTest` calls `at` with two inputs. The opaque checks reject wrong arity before wrapping. |
| CaseExpression · T-Case | An unsuccessful CoreV0 CLI exit for a guarded scalar case. | [Lowering.match_expression](../../../compiler/frontend/src/frontend/lowering/Lowering.terl) accepts the guarded row in `PatternTest` with covering successors. `GuardedOk` lacks such a successor. |
| ConstructorPattern · T-ConstructorPattern | Declared `Some` and `None` patterns over Dynamic. | [Patterns.plan and exhaustive](../../../compiler/frontend/src/frontend/lowering/Patterns.terl) require owner, arity, payload types and coverage. `PatternTest` succeeds. `WrongTag` and `WrongArity` fail. |

The remaining six initial forms use the following rules and checks.

* **T-IntLiteral and T-StringLiteral.** A well-formed [literal](../TERLAN_CORE_TYPING_SPEC.md#literals)
  has its scalar type. [LiteralDecoder.decoded](../../../compiler/frontend/src/frontend/lowering/LiteralDecoder.terl)
  supplies its value. In `DataTest`, 7 has type Int and `"left"` has type
  String. Substituting 7 for a string in `WrongList` fails the element
  premise. The integer itself is well formed.
* **T-Tuple and T-List.** The [product and list rules](../TERLAN_CORE_TYPING_SPEC.md#tuples-and-lists)
  keep positional types for a tuple and one element type for a list.
  [AggregateLowering.aggregate](../../../compiler/frontend/src/frontend/lowering/AggregateLowering.terl)
  lowers both. [DataFormsTest](../../../compiler/calculus/DataFormsTest.terl)
  uses the staged list library and checks the ordered constants, list
  operands and tuple construction. Swapping the list inputs changes the
  first field of the tested pair. `WrongList` fails with `lower.type`.
* **K-TypeParams.** Extend Κ with the distinct formal declarations and
  their declared kinds while checking the signature and body. Each
  actual argument must have the kind of its formal. See
  [Substitutions.signature_scope](../../../compiler/frontend/src/frontend/typing/Substitutions.terl)
  and the [kind rules](EXTENSIONS.md#kinds-substitution-and-hidden-arguments).
  `Option` fills a unary constructor slot in `PolymorphismTest`.
  `WrongKind` requires a binary constructor.
* **T-TraitTargetCall.** Apply the [trait rule](../TERLAN_CORE_TYPING_SPEC.md#traits-and-constraints)
  to the instantiated receiver and arguments. The selected `Apply`
  method returns `Option[Bool]` in this example. The
  [comparison](../../../compiler/calculus/src/calculus/Extensions.terl)
  pairs the resolved method with the emitted call and catches a change
  of callback. In `WrongKind` the method selection itself fails.

The guarded case is an example of a profile restriction. Its indexed
classification supplies no evidence for all guarded or nested matches.
Likewise an ordinary local call gives no evidence for a callback, an
overloaded method or a same-named opaque constructor. The scalar, matching
and extension chapters give the additional premises, conclusions, rule
cases and negative inputs. Unreachable bodies may be absent from an
emitted program. Only the restricted [owner inventory](../../../compiler/proof/README.md#checking-the-owner-module)
examines such sites here.

### One complete trace

1. The [grammar](../../grammar/TERLAN_SYNTAX_SPEC.ebnf) names
   `RefutableBinding`. The index row of that name points to
   [T-RefutableBinding](../TERLAN_CORE_TYPING_SPEC.md#refutable-bindings-t-refutablebinding)
   and `calculus-fragment-check`. The rule requires each unmatched value
   to inhabit the enclosing sequence result.
2. [BindingTest](../../../compiler/calculus/fixtures/BindingTest.terl)
   binds `Ok(value)` from `Result[Int, Int]`. It returns
   `Result[Bool, Int]`. Full coverage of the Ok payload leaves exactly
   `Err(Int)`. [Patterns.propagates](../../../compiler/frontend/src/frontend/lowering/Patterns.terl)
   checks that residual. `BadResidual` instead restricts the Ok payload.
3. [Lowering.bind_pattern](../../../compiler/frontend/src/frontend/lowering/Lowering.terl)
   emits a guard whose fallback captures and rereads the unmatched
   subject. The [gate](../../../compiler/calculus/check.sh) compiles and
   runs `propagate_original_error` on each producer's own output.
4. [Check](../../../compiler/calculus/Check.terls) calls
   [Artifact.test_image](../../../compiler/proof/src/verification/Artifact.terl),
   then [Matching.propagation](../../../compiler/calculus/src/calculus/Matching.terl).
   The assertion requires the fallback read to use the captured binding.
   [Replay.change](../../../compiler/calculus/src/calculus/Replay.terl)
   redirects it to the spare result. The new image must decode, lose that
   assertion and execute to false. The source example expects `Err(37)`
   and the spare contains `Err(83)`. Returning a different Int error
   preserves the tag and still fails the test.

## Compiler correspondence

Fix a source snapshot, platform sources, target, compiler, syntax options,
mode and test entry. Form three relations for this fixed input.

* **Source to frontend.** A term occurrence corresponds to its module,
  enclosing body and arena node. The syntax children retain operand and
  clause order. `Package.calls` supplies the reference edge, value type
  or selected declaration for each inspected occurrence. A declaration's
  identity is local to this compilation. A consistent renaming transports
  identities by a bijection.
* **Values and environments.** Relate equal signed integers and Booleans.
  Relate products pointwise in declaration order, sums by owner, tag and
  related fields, and a live declaration in ρ to its related slot in the
  current activation. Ignore dead slots. For P, relate `wrap_P(n)` to
  the tagged VM payload containing n. A backend with erased wrappers
  would instead relate it to n at the known P type. That backend must
  still implement the [opaque observations](MATCHING.md#opaque-calls).
* **Control.** Relate the source expression and continuation to the
  corresponding VM function, current instruction, remaining operands
  and return frames. A branch retains only the relevant outer bindings
  at the join. A call pairs the parameter slots with the evaluated
  arguments and saves the caller's continuation. Its return must resume
  that continuation at the expected result type.

The **type obligation** requires every inspected source type to agree
with the target representation and the consumers of its result. For
**value agreement**, a finite successful source execution must reach a
related target result. For **failure agreement**, a specified failure
must have the same kind at the related source site. Unselected branches
must have no observable effect. Resource exhaustion gives no conclusion.

A simulation would have to match each source transition by a finite
sequence of target steps and restore these relations. A lookup absorbed
into a consumer can cost zero target steps if the operand is already
available, its identity is preserved and the pending source work strictly
decreases. The [local fusion argument](RESOLVED_SCALARS.md#validating-local-and-literal-fusion)
accounts for this case. It does not cover every optimization.

### What the checks observe

The self-hosted path uses `load_project`, `begin_lowering` and `finish`.
The checker retains the paired Package and Program and checks the exact
test-image encoding against the selected artifact before inspecting
decoded code. A saved executable alone lacks some of these witnesses.

Library discovery can take more than one VM launch. The native driver
builds the option and launch fixtures from cold inputs.
[PlatformTest](../../../compiler/calculus/PlatformTest.terl) prepares
their imports in metered stages, links each application and lowers it
again on the native and VM-hosted frontends. Both must reproduce the
cold image bytes and execute the decoded result. Both must also reject
the pure launch read during compilation. This exercises the staged
frontend separately from the saved compiler's single-launch CLI.
The list and mailbox comparisons use a staged linker and a fresh
encode/decode round trip.

[ReceiverDemandTest](../../../compiler/frontend/tests/frontend/linking/ReceiverDemandTest.terl)
checks how imported methods affect discovery. A call at the start of
a method on its own local sum can defer scalar providers. A different
receiver must reopen discovery even when the selector spelling is
unchanged. This decision chooses dependencies. It cannot authorize the
call, which still needs ordinary resolution and typing.

Both paths trust the parser, linking inputs, platform declarations,
encoder, decoder and execution engine. The native frontend and
VM-hosted compiler share sources and runtime code.

The scalar comparison evaluates a separate source judgment, compares
binding edges and arm priority, and executes the entry. A same-typed
read redirected to a different live Int and a permutation of overlapping
arms both violate the relation. A consistent rename passes. A partial
conditional fails with `lower.condition` before execution in this
fragment. There is no observed `if_clause` run for that source.

The [resolution test](../../../compiler/calculus/ResolutionTest.terl)
marks an otherwise valid local use as having a pending type obligation
in the resolved call table. Both uninterrupted lowering and lowering
resumed just before that use must report `lower.type` at the use itself.
The original resolved input must still produce the same body. This
checks the shortcut for an empty table of pending obligations.

The fragment comparisons inspect selected edges and require discriminating
observations on the [worked examples](EXTENSIONS.md). For an altered
instruction the checker preserves its VM provider, keeps the original
image unchanged, requires a new decodable image and checks the altered
behavior. Provider equality alone cannot establish source typing. These
are finite comparisons. A universal simulation and equivalence of
generated native executables remain separate obligations.

## Running the checks

From the repository root with the documented local seed or existing
trusted tool pair, run these commands under the workspace build policy.

```sh
make build
make calculus-check
```

`calculus-check` includes `core-typing-spec-check`, `proof-correspondence-check`,
`proof-fusion-check`,
`proof-opaque-check`, `proof-owner-check` and `calculus-fragment-check`.
Run the last target alone while changing matching or extension fixtures.
It checks exact test names, expected diagnostics, execution counts, changed
instructions and the dynamic index trap. Use `make proof-check` for the
separate proof-kernel and constructor obligations.

### Checking the index

`make core-typing-spec-check` runs the [validator tests](../../../compiler/calculus/spec/TypingSpecTest.terl)
in the VM, then builds a [native Terlan checker](../../../compiler/calculus/Spec.terls)
for the repository files. Its [validation rules](../../../compiler/calculus/spec/TypingSpec.terl)
check the required document terms, initial forms, six nonempty fields,
unique names, classification, grammar production and Make target. A
missing input or a failed test fails the target. Running an indexed
target remains a separate check of the actual behavior.

Use the package reader's TOML subset for the index. Write `schema = 1`
first and give each `[[forms]]` table six single-line string assignments.
Use unescaped quoted values and bare keys. Blank lines and comments are
allowed. Reference literal targets defined in the root Makefile. All four
inputs are bounded to one MiB each. No Cargo build, platform TOML binding
or legacy Make include is required.
