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

After rebuilding the self-hosted tools with `make build`, run
`make proof-kernel-check`. It matches the required tests by name
against discovery and all three runs (direct VM, native and saved VM).
Update the inventory in [kernel.sh](../../compiler/proof/kernel.sh)
when the suite changes. The direct and native runs require full
declaration coverage. The compiler image also builds the seven proposition
tests and the substitution property from source in separate launches under
the normal guest budget. The gate runs each resulting image and checks
the exact test names. The native compiler produces the saved image for
the full library.

The suite checks all 21 variants, malformed premises, projection
dependencies, scoped discharge, branch leakage, incorrect goals and
resource limits. A separate rejected client attempts to construct a
checked result.

## In-memory limits

For already constructed, finite, acyclic inputs, `Kernel.check` rejects
either symbol key above 512 UTF-8 bytes before comparing the tables.
The proof and each explicit formula have independent depth limits of 32,
counting the root. A shared budget of 256 nodes charges every proof node
and every occurrence of a formula node, including annotations, context
and goal. A goal, a proof leaf and its annotation require at least three
nodes, so at most 253 input bindings can fit. Exceeding these bounds
returns `Err(Failure.LIMIT)` without issuing a judgment.

The node budget also bounds work during inference. Each inferred formula
fits within the charges for its proof subtree. An assumption or falsehood
elimination uses an explicit formula. An introduction pays for the new
connective with its proof node. Other eliminations select a subformula or
a branch conclusion. Thus an intermediate formula has at most 256 nodes
and depth at most 63 (32 explicit levels plus 31 introductions).
There is at most one formula comparison per proof node and one final goal
comparison. Every live ID costs at least one node, either in the input
context or in a proof step along the current path. A lookup or removal
visits at most 256 bindings. Checking uniqueness uses one lookup per
input binding. Each rule uses at most two unions, each with at most 256
lookups. These are bounds on logical operations, independent of the
numeric values of IDs. They assume the usual list and string size
primitives and give no guarantee about VM fuel or host allocation.

For bounded syntax operations, import [FormulaLimits](FormulaLimits.terl).
`try_same` checks both inputs before structural comparison. `Ok(false)`
means distinct formulas. `try_substitute` checks both the replacement
and the expanded result before constructing it. It charges the replacement
at each use, starting at the replaced variable's depth, without substituting
inside it. Each input node contributes at least one output node. Both operations
use depth 32 and 255 nodes per formula (a binary formula has odd size)
and report `Err(FormulaLimit)` on exhaustion. The original `same` and
`substitute` remain available for caller-bounded syntax.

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
A result is closed exactly when U is empty. Limit errors convey no
logical conclusion. Construction, decoding and the caller's choice of
symbol identity remain external obligations. This argument has no
mechanically checked link to the implementation or compiler.
