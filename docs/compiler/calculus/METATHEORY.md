# Safety of the resolved fragment

## Statement and assumptions

Fix a well-formed Δ of closed, finite product and nominal sum declarations,
one-field opaque aliases and monomorphic first-order functions. Each
function has one declaration, distinct parameters, a checked body at the
declared result and a fixed lexical owner. For an explicit constructor
use the [one-clause dispatch premises](MATCHING.md#opaque-calls).
Recursive call edges are permitted. Declarations and constructor tags do
not change during a run. Within this fragment Κ and the variable part of
C are empty. Visibility and constructor context are fixed by the body.

Use the [scalar rules](RESOLVED_SCALARS.md#typing-and-evaluation) and
[matching rules](MATCHING.md). Include ordered cases, bare and explicit
refutable sequences, products, injections, closed named calls, wrap and
owner projection. Equality on data, when used, is structural on values of
the same closed type. Integer order includes the signed comparisons used
in the examples. The only partial scalar operation here is signed division.
Types are equal up to expansion of transparent names and pointwise equality
of components. A variant can be used in a declared sum containing that
instantiated variant. No unchecked coercion, mutation, foreign call,
resource limit, parser recovery or concurrency is part of this relation.
The [bounded extensions](EXTENSIONS.md) make their own additional assumptions.

For every result type T and closed resolved e with `∅ ⊢ e : T` under
these assumptions, start in `eval(e, ∅, halt)`. For every finite number
of semantic steps from that state, the resulting configuration satisfies
the invariant below. It is exactly one of the following.

1. A final return of a value inhabiting T.
2. A specified arithmetic failure at an evaluated division.
3. A configuration with a unique next step, which again satisfies the invariant.

This is a written argument about the relation defined here. The judgments
do not assert that a particular compiler accepts exactly these terms.
Neither the proof kernel nor the VM checks this theorem.

## Configurations

Use control `eval(e, ρ)`, `ret(v)`, `try(v, rows, ρ)` or `fault(site)`
and a stack K. A frame retains its original environment and lexical
context, the unevaluated subterms or remaining rows, and any values
already computed. A return to a frame uses its saved state. There is no
implicit access to a callee's locals. A fault discards K and is terminal.
In the rules below pushing a frame starts evaluation of its requested
child. A transfer into a chosen body starts evaluation with the stated
environment and the continuation of the enclosing expression. Thus the
body's result goes to the same parent.

* `ρ ⊨ Γ` when every live declaration d in Γ maps to a value of Γ(d).
  A resolved reference names exactly that declaration in its lexical
  frame. Frames saved across calls have independent environments, even
  if they name the same function and syntax node.
* `K : A ⇒ T` means that delivering an A value is the next obligation
  and T is the outer result. The empty stack requires A = T, allowing
  the stated variant inclusion. A frame `F : A ⇒ B` above `K : B ⇒ T`
  must carry a well-typed saved context satisfying agreement. Its pending
  children typecheck in the indicated saved or extended contexts. Its
  stored values inhabit the consumed input types.
* For eval require the current term at A, agreement for its live Γ and
  `K : A ⇒ T`. For ret require the value at A and the same stack typing.
  For try require v at the subject type, typed rows at A, agreement at
  the start of row selection and membership of v in the domain covered
  by the remaining rows. For an explicit fallback this domain need only
  include the possible mismatches. For fault require a reached division
  site with the specified failing operands.

The try invariant uses **unguarded** coverage. After an unsuccessful
unguarded row the subject lies outside its denotation. After a failed
guard none of the required coverage came from that row. Thus coverage
by the suffix holds in either case.

## Auxiliary arguments

**Environment extension and restoration.** For fresh d and `v : A`,
each old lookup in `ρ[d ↦ v]` has its former value, and d has exactly
v. This proves agreement for the extended Γ. Iteration proves the
finite disjoint extension case. Restoring the saved map reestablishes
the original agreement by its frame premise. A renamed binder and all
its edges induce the same lookup under the corresponding bijection.
The source identities in this argument refer to declarations within an
activation. Numeric slot reuse in a different activation has no bearing
on lexical freshness.

**Canonical forms.** By induction over value formation, an Int is in
the signed 64-bit interval, a Bool is true or false, a product has exactly
its ordered typed components, and a sum value has one permitted tag with
its declared fields. A P value has shape `wrap_P(n)` for an Int n.
Transparent expansion does not change the shape. Variant inclusion
retains the original tag and payload. The wrapper case requires no
inequality about n.

**Matching.** Induct on the pattern. Wildcard and capture always succeed,
and the capture has the subject type. A literal succeeds exactly on its
typed singleton. For a tuple, canonical forms supply the arity, and the
induction hypotheses on the fields give pointwise membership and agreement
for disjoint captures. A constructor first compares its resolved tag.
Unequal tags miss. Equal tags give the declared payload types and reduce
to the tuple argument. On any failure discard pending captures. Consequently
matching is total and deterministic on typed values, succeeds exactly
on the denotation, and extends the environment soundly on success.

**Coverage.** Subtracting unguarded pattern denotations leaves a superset
of the values that can reach the next row. This follows by induction from
the matching lemma and the possibility that a predicate returns false.
An empty final residual implies that selection cannot run out of rows.
Coverage grants no permission to skip an earlier predicate. A predicate
can itself fail or diverge.

## Transition cases

The table gives both the next action and the reason its frame type or
return type is valid. Ranges, choices and row order are fixed before
running. A premise requiring evaluation of a subterm always pushes a
frame with that subterm's static type as input.

| Rule or frame | Step and preservation | Why a step is determined |
|---|---|---|
| T-IntLiteral, T-BoolLiteral | Return the literal at its formation type. | Checked range or Boolean syntax fixes one value. |
| T-Var | Return ρ(d) at Γ(d). | Agreement and functional lookup give one value. |
| T-Let and sequence | Evaluate the initializer in the incoming environment. Its result extends the remaining sequence by the fresh declaration. The last expression receives the sequence continuation. | The next expression is fixed. Extension and restoration give the two required agreements. |
| T-Equal, T-Less and signed order | Evaluate the left operand, save it and evaluate the right. Return the Boolean comparison. | Equal operand types and canonical forms give a total specified comparison. |
| T-And | Evaluate the left Boolean. False returns false. True enters the right Boolean with the parent continuation. | The two Boolean cases are exhaustive and disjoint. |
| T-Div | Evaluate both Int operands in order. A zero divisor or minimum Int divided by −1 yields fault, otherwise return the quotient rounded toward zero. | Outside those cases the quotient is representable and unique. |
| T-If | Evaluate the first remaining guard. True enters its scoped body. False resumes the tail with the saved environment. A final wildcard enters its body directly. | Canonical Booleans and the mandatory fallback prevent exhaustion. All arms have the parent result type. |
| T-Tuple and sum injection | Evaluate fields left to right with a prefix frame. At completion return the tuple or the selected tag and fields. | Each field has the next required type. The empty prefix and zero remaining fields include nullary construction. |
| T-Case | Evaluate the subject once, then enter try with all rows and the saved environment. | Coverage supplies the initial try premise. |
| T-ConstructorPattern and product, capture, literal and wildcard rows | On miss resume try with the suffix and original state. On match install its captures for the selected body or predicate. | The matching lemma gives either a unique extension or a miss. The suffix lemma maintains coverage. |
| T-GuardedArm | Save subject, suffix and base environment while the predicate evaluates. True enters the body under the match extension. False restores the saved selection state. | The predicate has Bool type. Only the chosen transition is enabled. |
| T-RefutableBinding | Evaluate the source. On success extend for the continuation. On miss deliver the original subject to the sequence's parent. | The residual premise admits the unmatched value at the sequence type. A total pattern cannot take this second step. |
| Explicit `when` | On success advance to the next binding or continuation. On miss enter try for the fallback with the block's initial environment. | The first failing subject is fixed. The fallback covers each possible residual. |
| T-Call and T-OpaqueCall | Evaluate arguments in order. At full arity install the parameter map in the selected declaration's context and evaluate its body. The caller expects the declared result. | Unique resolution, arity, agreement and checked bodies justify the transfer, also on a recursive edge. |
| T-OpaqueWrap | Evaluate the Int argument, then return `wrap_P(n)`. | The dispatch lemma selects wrapping unambiguously. |
| Owner return projection | Evaluate the P result, then return its Int component. | Owner authorization and canonical forms justify the unique projection. |
| Group, transparent equality and variant inclusion | Pass control through to the underlying term. The same value inhabits the required type. | These are static witnesses. They add no alternative runtime transition. |
| Return and fault | A return with no frame has type T. Otherwise consume the unique top frame above. A fault has no successor. | Stack decomposition and terminal forms are disjoint. |

**Preservation.** Induct on the step using the corresponding table row.
A pushed frame has the indicated input type, and its output is exactly
what the old K required. A popped frame supplies the pretyped child,
return or permitted fault. Agreement, matching and coverage discharge
the scope and selection side conditions. An initial empty environment
and halt satisfy the invariant, so induction on the length of the trace
gives it at all reachable states.

**Progress and determinism.** Inspect the current control. A well-typed
eval has a row above, try has a next row by coverage, and a nonterminal
return has a uniquely shaped top frame. The right column selects one
transition. Neither a missing variable, an unhandled match nor a malformed
argument list can occur. Such states would be stuck if admitted. A value
`Err(e)` is ordinary data. Infinite traces are possible through recursive
calls. Exhausting VM fuel does not decide divergence.

No universal simulation follows from these arguments. The
[correspondence checks](README.md#compiler-correspondence) inspect
specific compiler runs. Native calling conventions, host operations and
the implementation of the compiler remain separate trust obligations.
