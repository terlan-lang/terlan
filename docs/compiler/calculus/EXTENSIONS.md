# Extensions of the resolved fragment

Each section extends the [configuration invariant](METATHEORY.md#configurations)
under the stated restrictions. Read Γ and ρ at declaration identities.
Κ tracks type constructors and constant parameters. C carries in-scope
evidence and permitted operations. All functions have a fixed resolution
before evaluation. Assume closed, well-kinded substitutions, unique
implementations, immutable data and adequate VM resources unless a rule
below adds a state component.

These are written cases for small fragments. Each [executable comparison](../../../compiler/calculus/src/calculus/Extensions.terl)
checks selected edges of one linked program. The [driver](../../../compiler/calculus/Check.terls)
requires a different observable result from every altered program.
[Invalid inputs](../../../tests/fixtures/calculus/) exercise static premises.
The cases do not establish safety of arbitrary combinations of features.

## Functions, capture and recursion

**T-Lambda.** For a function type `A → B`, check the body at B with a
fresh parameter of A. Compute its free declaration set F in the defining
lexical scope. Evaluating the lambda stores its code and `ρ restricted to F`.
A function value is a closed named target or such a closure, with a body
checked under the stored context and the parameter. Function equality
is outside this fragment.

**Application.** Evaluate the function, then its arguments in source
order. Invoke using the stored environment extended by the arguments,
with a continuation expecting B. A named recursive call reuses its checked
declaration. A tail call can reuse the parent continuation after its
arguments and captures have been secured. For this example integer
addition and subtraction have representable intermediate results.

Restriction preserves agreement by lookup on F. Extension and frame
restoration follow from the core lemmas. Inversion of the function type
supplies a unique callable body, so invocation preserves the expected
result and has a next step. This argument uses no induction on call
depth. An infinite chain of invocations is possible.

[ClosureTest](../../../compiler/calculus/fixtures/ClosureTest.terl) calls
`again` with 4, two captured integers and a counter of 3. After three
tail transfers the callback computes `4 + 17 − 13 = 8`.
[Lowering.free_slots and closure](../../../compiler/frontend/src/frontend/lowering/Lowering.terl)
supply the layout. The check compares the lexical references, parameter,
two live captures, callback owner, recursive edge and invocation. Replacing
the first capture read by the second one yields 4.

## Kinds, substitution and hidden arguments

**K-Constructor.** Assign `Option` kind `* → *` and each of Int and Bool
kind `*`. Type application consumes exactly the declared slots. In the
example `Apply[F[_]]` requires a unary constructor. Its method transports
`F[A → B]` and `F[A]` to `F[B]`. Infer a single substitution per call,
then check receiver, arguments and result under that substitution.
[ValueTypes.constructor_arity](../../../compiler/frontend/src/frontend/typing/ValueTypes.terl)
and [Substitutions](../../../compiler/frontend/src/frontend/typing/Substitutions.terl)
implement the corresponding checks.

For substitution, map a formal **declaration** to a type of its kind.
Look up occurrences in their declaring arena. Under a binder, remove
its key and choose a fresh identity disjoint from the range. Induct on
type formation. Variables use the substitution premise or their old kind.
Applications retain arity and argument kinds by induction. Arrows and
products retain the component derivations. In a method body apply the
same substitution to Γ, parameters and result. Lookup commutes with it,
and a call instantiates the chosen signature consistently. The bound
and lookup hypotheses must still hold after substitution. This is the
extra premise for the dispatch case below.

Type application has no independent value step. Dispatch to the uniquely
selected method and use the case and invocation rules. In
[PolymorphismTest](../../../compiler/calculus/fixtures/PolymorphismTest.terl)
the instance is `Option` and the callback has type `Int → Bool`.
Two `Some` tags select the callback arm. Replacing `positive` by the
same-typed `negative` changes the result at 7. `WrongKind` asks for two
slots and loses the applicable method at the call.

**K-Existential.** For a fresh α, require `D[α]` of kind `*` under
`Κ, α : *`. Bind α within `exists α. D[α]`. Transport the resulting
closed type as one abstract argument. Only identity at that argument
or an independent field projection is available here. Substitution acts
on the free parameters of D under the fresh binder. Consequently α
cannot enter the caller's context or appear free in the result. Inversion
at `Envelope[Hidden]` supplies an Int label and a `Slot[Hidden]`. A return
preserves the entire envelope and label projection consumes only its
first field. These cases reduce to the product and call rules.

[AbstractTest](../../../compiler/calculus/fixtures/AbstractTest.terl) uses
`Hidden = exists T. Box[T]` and two empty slots with visible labels 13
and 21. The check requires the same resolved existential alias on both
parameters and the result, then redirects the result's local read.
`WitnessEscape` attempts to return the same envelope as
`Envelope[Box[Int]]`. It fails at the return. This tests abstract type
identity. It establishes no general rule for packing an inhabited
existential or opening a witness.

**T-ExistsReturn.** At the result of an function with no receiver and
an explicit return annotation, allow the following introduction.

```text
Δ(H) = exists α. F[α]        Δ(F) = struct F[β : *] { … }
Κ ⊢ τ : *                    Γ ; Δ ; Κ ; C ⊢ e : F[τ]
────────────────────────────────────────────────────────────
Γ ; Δ ; Κ ; C ⊢ return e ⇐ H
```

Here `return` names the result boundary of the body. H is a non-opaque
alias with no parameters. Its body binds one variable, used directly
as the single argument of a simple struct name. Resolve F in the alias's module
and compare the defining module and declaration with those of the
checked expression. Require a complete type argument, even when the
runtime record carries no type tags for it. A missing argument, a
constant in place of α or a second struct of the same name fails this
rule. Ordinary result compatibility still admits H itself.

Evaluate e once and keep the record and its fields unchanged. The
caller sees H. It can pass the value on, store it in an H field and
read independent fields of the enclosing record. There is no operation
here to project a field of F through H or recover F[Int], even in the
alias's module. Packing does not extend argument compatibility, field
initialization, branch unification or conversion inside another type.
This is a rule for static typing. It makes no claim about hiding the
runtime representation from the VM.

[Lowering](../../../compiler/frontend/src/frontend/lowering/Lowering.terl)
keeps the result family across a suspended body. It lets the arms infer
one type before [checking the witness](../../../compiler/frontend/src/frontend/lowering/RuntimeTypes.terl).
[ExistentialTest](../../../compiler/frontend/tests/frontend/runtime/ExistentialTest.terl)
checks the resulting payload after execution and image replay, distinguishes
same-named declarations in different modules and checks the failing
expressions for witness escape. These tests cover reachable bodies. They
do not establish a general representation-independence theorem.

## Arrays and widths

**K-ConstWidth and T-Array.** Apply the [built-in array rules](../TERLAN_CORE_TYPING_SPEC.md#arrays-and-width-parameters-k-constwidth-t-array-t-arrayread)
only after ordinary lookup leaves the unqualified name `Array` unresolved.
An imported declaration keeps its identity. Κ distinguishes a width
parameter of kind `const Int` from a type of kind `*`. Use the same
nonnegative width for every occurrence of a parameter, whether given
explicitly, inferred from an argument, or forwarded from an outer scope.
In an open body a width is rigid. Even equal actual counts at a caller
cannot identify two different formal declarations.

A width substitution preserves every equality between rigid occurrences.
The induction on array formation preserves its element type and exact
length. [ValueTypes.fixed_array](../../../compiler/frontend/src/frontend/typing/ValueTypes.terl)
keeps the element and width separate. Inference collects each equation,
[unification](../../../compiler/frontend/src/frontend/typing/Unification.terl)
compares both parts, and lowering requires each symbolic width to name
a declared const parameter. An unmatched type-name occurrence cannot
supply an executable width. This fragment needs no arithmetic on sizes.

**T-ArrayRead.** Evaluate literal elements left to right, then retain
their ordered sequence. Indexing evaluates the collection before the
index. Inversion gives exactly n elements of the specified type and an
Int i. For `0 ≤ i < n` select the unique element i. Otherwise signal
`exec.index`. This adds one specified fault to progress and preservation.
The [closed index evaluator](../../../compiler/frontend/src/frontend/typing/TupleIndex.terl)
checks integer literals, grouping, unary minus and checked arithmetic
with `+`, `-`, `*`, `div` and `rem`. An evaluated negative position is
invalid for every width. For an upper bound the width must also be known.
A reference, overflow or division by zero gives no constant index from
this evaluator. Operand evaluation and its failures remain observable.

[ArrayTest](../../../compiler/calculus/fixtures/ArrayTest.terl) and
[SizeTest](../../../compiler/calculus/fixtures/SizeTest.terl) read position
1 of `#[11, 23]`. One formal width is 2. The other is a binder whose
call instance must supply 2. The check follows the list operands, typed
parameter, call target and `LIST_INDEX`. Reversing the elements returns
11. Changing the dynamic argument to 2 reaches `exec.index`. Literal
indices −1 and `1 + 1` fail before emission. The
[frontend tests](../../../compiler/frontend/tests/frontend/runtime/ArrayWidthTest.terl)
also exercise cross-module forwarding, repeated widths, argument kinds
and independent formal widths.

## Traits and structural evidence

**T-Reader.** Under `T ⇒ {key: Int}` allow selection of `key` at Int
from a value of T. At application require a unique visible field of
that name and type in the actual layout. Carry a reader restricted to
that substitution and invocation. The corresponding trait rule requires
a unique implementation satisfying the instantiated method signature.
[StructuralBounds.check](../../../compiler/frontend/src/frontend/typing/StructuralBounds.terl)
finds field evidence and [CallLowering.readers](../../../compiler/frontend/src/frontend/lowering/CallLowering.terl)
passes the reader. A reader cannot be inferred merely from another
field having the same type.

Extend agreement with the obligation that the selected reader returns
the named field on every record of the admitted layout. Evaluate field
initializers in source order, store them in declaration order, then
project using the witness. The layout bijection and product inversion
prove agreement and uniqueness. Installing and dropping evidence with
the frame preserves its scope. The unique trait target uses the ordinary
call case after substitution.

[EvidenceTest](../../../compiler/calculus/fixtures/EvidenceTest.terl)
writes `other` before `key`. Its reader selects slot 0, containing 13.
The altered reader selects slot 1, containing 29. `MissingField` fails
the bound. The trait comparison uses the `Apply` implementation above.

## Launch capabilities and host operations

**T-LaunchCount.** Model the host by a fixed launch vector L of
representable length. Admit its length query in C for an ordinary test
entry, and exclude it from a pure one. Require resolution to the
platform declaration and the zero-argument signature returning Int.
This example grants no file, process creation or network authority.

The host step reads `length(L)` without changing L. Preservation uses
the length bound. Progress and determinism require a total, stable
implementation of this query. The [launch object](../../../compiler/vm/src/vm/runtime/Launch.terl)
and primitive dispatch are trusted for this observation. A different
host or an operation that can fail needs its own relation for effects
and failures.

[HostTest](../../../compiler/calculus/fixtures/HostTest.terl) selects
`ARG_COUNT`. Substituting literal zero agrees at the empty launch.
With one argument the real test returns false and the changed one
returns true. `ImpureRead` is rejected with `effect.pure`. This exercises
one VM boundary and its effect check. Native ABI preservation remains open.

## Typed mailboxes

**T-SelfMail.** Fix one running process, one initially empty Int mailbox,
no other senders and an ordinary launch authorized to use the process
operations. Its handle and the payload of each message must agree at
Int. Sending appends to the FIFO and returns Unit. Receiving removes
the head. An empty receive would wait for a matching sender. Restrict
the checked program to traces whose receive prefixes have a preceding
unconsumed send.

Extend agreement by a queue of well-typed payloads equal to the sent
sequence minus the consumed prefix. Induct on the steps. A send adds
a typed tail, an enabled receive returns the unique typed head, and
a suspension preserves the queue and local control. The prefix premise
ensures progress at every receive. Under this single-sender restriction,
removing scheduling pauses gives the same order for every permitted
schedule. A scheduler that never resumes a process supplies no liveness
guarantee. There is no determinism claim for competing senders.

[MailTest](../../../compiler/calculus/fixtures/MailTest.terl) sends 17
then 29. [MailboxTest](../../../compiler/calculus/MailboxTest.terl)
uses the frontend's staged platform library, compares the emitted sequence
and channel layouts, then exchanges the two send positions. It checks
the entire execution outcome uninterrupted and at quanta 1 and 7, with
actual suspensions. All three original runs return true and the changed
runs return false. `WrongMessage` attempts to send Bool and must fail
with `lower.type`. The [runtime queue](../../../compiler/vm/src/vm/runtime/RunQueue.terl)
and the staged loader are in the trusted base for this test.
