# Constructive evidence

`Proposition` provides syntax and capture-free replacement of one free
variable in a binder-free formula. Structural equality keeps the order
of operands. Variable IDs index a caller-defined symbol table. The table
key must identify the interpretation and change when the interpretation
changes. The caller is responsible for that correspondence.

`Kernel.check` takes an expected symbol table, a permitted context, a goal
and an untrusted finite tree. `Checked` is an opaque result issued in that
module. The only logical dependencies currently permitted are assumptions.
There is no axiom primitive or callback. `dependencies` therefore returns
an empty list even on open judgments. Use `assumptions` to inspect the
actual open bindings. Recheck imported trees. Never treat serialized
result fields as authority.

`Rules` constructs candidates with numbered premise IDs and local IDs.
`replay` checks the tree against the caller's citations and goal. The
order of citations is irrelevant because IDs are explicit. For example,
to check modus ponens, supply binding 0 for P → Q and binding 1 for P,
and require Q. The decidable Clavius helper needs P ∨ ¬P as binding 0.
Its result remains conditional on that assumption.

Run `make proof-kernel-check`. The suite checks all 21 variants,
malformed premises, projection dependencies, scoped discharge, branch
leakage, incorrect goals and resource limits. A separate rejected client
attempts to construct a checked result.

## Soundness argument

Fix a well-formed table Σ and an environment Γ of distinct assumption IDs
with well-formed formulas. If checking returns a result with conclusion P
and uses U, then U is a consistent subenvironment of Γ and U ⊢ P in
intuitionistic propositional logic over Σ. This is a written argument
about the successful paths of `infer`. It assumes correct structural
equality, immutable values, well-typed inputs and faithful execution.

Induct on the successful recursive calls. Weakening permits any child
derivation to be used in a consistent larger environment. Two children
checked under the same environment can only record identical formulas
for a common ID, so their union is consistent.

| Last rule | Induction step |
|---|---|
| Assume | Lookup checks both ID and formula. The singleton use derives the formula by assumption. |
| Discharge | The ID must be fresh. Apply implication introduction to the child derivation and remove only that ID. Weakening permits a vacuous discharge. |
| Apply | The first conclusion is an implication with exactly the second conclusion as antecedent. Weaken to the union and eliminate the implication. |
| Both | Weaken both subderivations to the union and introduce the conjunction. |
| First, Second | The child proves a conjunction. Eliminate it on the requested side, retaining every premise used by the child. |
| Left, Right | Introduce the disjunction from the proven side. Preflight checks both formulas against Σ. |
| Cases | The scrutinee proves a disjunction. Each branch extends Γ with its own distinct fresh ID. The two conclusions agree. Remove each branch's own ID and combine the remaining uses with the scrutinee uses. Apply disjunction elimination. |
| Absurd | The child proves falsehood. Eliminate it to the checked target using the same open environment. |

Finally `check` compares the inferred formula with the caller's goal.
A result is closed exactly when U is empty. Preflight bounds proof and
explicit formula depth separately at 32 and charges at most 256 nodes
across the tree, annotations, context and goal. Limit errors convey no
logical conclusion. These bounds apply to admitted in-memory inputs.
Construction, decoding, host memory, VM fuel and the caller's choice of
symbol identity remain external obligations. The argument does not
mechanically prove the implementation or the compiler.
