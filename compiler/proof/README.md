# Checking signed constructor payloads

Run `make proof-check` on Linux x86-64 from the repository root with a
current self-hosted toolchain. This runs the opaque boundary probes, standard
library tests, client forgery rejections, constructor checks, certificate replay,
[owner inventory](#checking-the-owner-module),
[scalar correspondence](../../docs/compiler/calculus/RESOLVED_SCALARS.md) and
[local and literal fusion](../../docs/compiler/calculus/RESOLVED_SCALARS.md#validating-local-and-literal-fusion).
The self-hosted `make check` also requests this gate. Ordinary application
compilation never requests it.

Run `make proof-opaque-check` for the owner and client boundary alone.
The native compiler checks each project directly. The compiler image
builds the same project in a fresh destination. The original fixture
must run both named tests on each path. The owner projection adds a
third test. For each of seven rejected projects, both paths must report
the same diagnostic and source range, and the compiler image must
leave no test image behind. The cases include unused and live arity
errors, a binary constructor called with one argument, raw returns in
both modules and projection in the client.

## Claim

Fix the exact test-mode VM image A, a fresh checked package for its
sources, and the selected declaration c. Interpret `Int` as signed 64-bit.
For every x in that domain, if c(x) evaluates to the standard Ok containing
the selected opaque wrapper with integer payload v, then v > 0. Require a
successful input separately. This check is scoped to the emitted body.
The [owner check](#checking-the-owner-module) covers an additional closed
fragment. Arbitrary clients, other programs and preservation by native
code generation remain open.

To check one artifact directly, use a fresh destination and run the
following jobs under the workspace build and test policy.

```sh
fixture=tests/language/opaque_admission/src
work=$(mktemp -d)
compiler/frontend/_build/native/Compile --build-tests --std std "$work/test.bin" "$fixture"
compiler/frontend/_build/native/Compile --run --std std compiler/frontend/src compiler/vm/src \
    compiler/proof/src compiler/proof/Verify.terls -- \
    "$fixture" admission Positive Positive "$work/test.bin"
```

The last five arguments select the input root, two module components,
constructor name and test image. A verified run prints the subject address,
contract version, path summary and replayed witness. A refutation prints the input and
returned payload. Vacuous safety fails the separate witness requirement.
Missing evidence, unsupported forms, resource exhaustion or any other
failure cannot satisfy the gate. Require a completed process, the exact
verdict and the expected nonzero number of cases. The native and image
checker drivers return 80 for the expected negative cases.

The gate checks a fixed list of 31 cases on each of two producers.
An unconditional wrapped one passes. Returning the input unconditionally
fails at zero. In the longest supported choice, the sixteenth guard
decides what happens at zero. The gate checks both an error and a
wrapped zero there. A seventeenth guard must yield an unverified result.
The gate repeats these three checks with both original client tests and
unreachable wrapped zeros between the first and last guards. Each image
must be checked in one launch under the normal VM instruction limit.
It also runs five translation audits per producer on the same saved
images. Each guest compilation, verification and audit must report
one metered execution. Across the proof targets, [execution.sh](execution.sh)
checks that each VM run reports exactly one summary with the required
number of entries and no unmetered work. Compiler diagnostics complete
the compiler entry. Expected VM failures must report trapped steps and
the specified trap. A negative guest verdict must reach the final
assertion in `Verify.terls`. A fuel trap fails the gate even when the
verdict text matches. See [Independent premise checks](#independent-premise-checks).
A path summary records the number of arms including the fallback and
the first selected arm for each input interval. Arm numbers start at
zero. For example, `N=0/Err/x Z=0/Err/x P=1/Ok/0` means that the
negative and zero intervals return the input as an error, and the
positive interval succeeds with a wrapped zero. An arm absent from
all three selections is unreachable. Extraction still checks its body.

## What is checked

1. `check.sh` invokes the native frontend and the shipped compiler image
   independently on each source variant. Each produces its own VM test
   image. The verifier is built from Terlan as a native host and as a VM
   image. The two runs share source code, standard library and build seed.
   A digest match between producers cannot establish correctness.
2. `Positive.verify` opens a new test-mode session, links the import closure
   and finishes lowering. It requires exact equality between the supplied
   bytes and the fresh image encoding before decoding the supplied artifact.
   The reader accepts up to 1 MiB. The VM decoder checks the image version
   and the reader requires test mode. There is no persisted proof cache.
   A new check always rebuilds the typed join. The gate records SHA-256
   identities for the inputs, tools and each checked image. The verdict
   has meaning only together with that run's inputs and subject.
3. `Constructor.extract` resolves a public, monomorphic opaque alias with
   one explicit clause. It checks the input, representation, Result type
   parameters and standard Ok and Err declarations. It joins typed call
   sites to emitted targets, requires a reachable caller, checks the
   function parameter and result, and walks the actual operands. The
   parameter slot is read directly by a local mask. An unmasked operand
   refers to an instruction. Numeric identifiers have session-local scope.
4. Supported results are a single return or an ordered choice with up to
   sixteen guards and a wildcard. The supported comparisons are `x < 0`,
   `x <= 0` and `x < 1`. Returns are Err(integer) or
   Ok(wrap(integer)), where the integer is the parameter or a signed
   literal. Branch order, operator, parameter references and literal
   values are checked against frontend evidence. Calls, arithmetic,
   effects and unrecognized payloads fall outside this fragment.
   The guard bound limits the accepted syntax. It gives no guarantee
   that a particular compilation or verification fits the VM budget.
   For example, even unreachable wrapped constants cost work during
   lowering and checking. A fuel trap leaves the artifact unverified.
5. `Claim.propose` builds an untrusted candidate with the selected
   declaration, parameter, result, ordered edges, decoded guard operands
   and three paths. Each
   path records its interval, witness, arm, return node, integer consumer,
   input ID, mask and payload. A proposed proof includes the four
   premises and a natural deduction tree. A proposed counterexample
   carries no proof.
6. `Audit.review` independently reconstructs the paths from the decoded
   function. Only `PROVED` allows a safety verdict. A counterexample
   requires a matching nonpositive path and successful VM reproduction.
   Any other decision leaves the claim unverified.
7. `Positive.observe_result` calls the decoded function with a separate
   nullary driver in a two-function VM program. It checks both nominal
   tags and the actual integer payload. The driver supplies only a constant
   and a direct call. It does not evaluate the guard on the checker's behalf.

### Arithmetic and interpretation

The three inclusive intervals [−2⁶³, −1], [0, 0], [1, 2⁶³−1] are pairwise
disjoint and cover every signed integer. Each allowed guard has constant
truth on each interval. For `x <= 0` the entire interval selects the arm
when its upper endpoint is at most zero and skips it when its lower
endpoint exceeds zero. For `x < 0` the corresponding tests are strictly
negative and nonnegative. For `x < 1` the interval selects the arm if
its upper endpoint is less than 1 and skips it if its lower endpoint is
at least 1. This covers the positive-width test used by
[Binary.decode_protocol_bits](../../std/binary/Binary.terl). The decoder
as a whole falls outside the fragment.

At the source, x is the single signed input and the right operand is an
integer literal. The [VM](../vm/src/vm/runtime/Machine.terl) executes
`LOCAL_LITERAL` by reading the left slot and passing it with the
embedded right operand to [Frame.apply](../vm/src/vm/runtime/Frame.terl).
For these two integer operators, comparison produces a Boolean without
subtraction, overflow or a numeric trap. The sign of x determines `x < 1`
because no integer lies strictly between 0 and 1. Equality at 1 selects
the next arm. The guard `x <= 1` splits the positive interval and
remains unsupported. Applying the tests left to right selects the first
matching arm for every x in that interval.
The final fallback covers what remains. An input payload is positive
throughout exactly when its interval's lower bound exceeds zero. A constant
payload is checked directly. No endpoint arithmetic can overflow.

For an arbitrary fixed x, variables 0, 1, 2 assert its membership in
negative N, zero Z and positive P. Variable 3 means success S. Variable 4
means success with a positive payload V. The first premise is
N ∨ (Z ∨ P). Each range R contributes R → (S → V) for a uniformly positive
success or R → (S → ⊥) for an error. A nonpositive success instead supplies
a refutation. Assume S, split on the partition, apply the selected premise
to the range assumption and S, and use falsehood elimination on error
branches. Discharge S. The result is **S → V relative to those four
premises**. The kernel alone cannot establish their arithmetic meaning.
The direct verifier constructs a local argument. The replay API checks the
interpretation again for each new session.

### Independent premise checks

`Claim.select` scans from left to right with interval bounds. The audit
starts at the decoded function result and follows its own instruction
references. It checks the three canonical ranges and witnesses, then
reads the guard and return IDs in order. It decodes the nominal tags,
unary layouts, parameter references and literal values directly.

`Audit.routes` computes the first matching return for each sign by
working backward. A wildcard selects its return for every sign. Given
the correct selections for the remaining arms, prepending a guard
replaces the selections for exactly the signs it accepts. `x < 0`
replaces N alone. Both `x <= 0` and `x < 1` replace N and Z. No supported
guard replaces P. This also visits shadowed arms. The audit requires the
exact guard ID, slot, operator and literal, even for comparisons with
identical truth sets. It compares all reconstructed routes with the
proposed indices and operand origins.

`Audit.logical` requires the fixed goal, a checked tree, exactly the
proposed open bindings and no extra dependencies. `Audit.judge` checks
those bindings against the decoded routes, including the distinction
between a successful return and a **positive** successful return. An input
payload is positive only on P. Literal payloads are checked directly.

The [audit driver](AuditTest.terls) keeps each resolved subject fixed
while changing candidate fields. It checks precise rejection reasons.

| Image | Control |
|---|---|
| Original | Reject wrong subject, slot, root, edges, interval, mask, operand ID, absent proof, invalid tree and false negative or positive premises. Recheck the intact candidate. |
| Positive-width guard | Reject a changed slot, altered or omitted threshold and even the equivalent `<= 0` guard. Reject an unsupported decoded `< 2`. Execute the exact signed minimum, zero, 1 and maximum. |
| Strict guard | The original tree still derives the goal from its original premises. Reject its false zero premise. Also reject an assertion that the zero success is positive. |
| Wrapped zero | Reject substitution of the input for the literal and the unchanged original proof about the wrong payload. |
| Overlapping guards | Reject a later matching arm even when it exists in the same decoded function. |

The direct verifier uses the contract version as a local symbol key.
Only the [replay API](#in-memory-certificate-replay) binds a proposal to
a particular compilation and issues an opaque judgment.

### Controls

| Source change or damaged evidence | Required observation |
|---|---|
| Original | Verified, VM returns 1 for input 1 |
| Use `x < 1` | Verified, VM returns 1 for input 1 |
| Use `x < 1` and wrap zero | Refuted, VM returns 0 for input 1 |
| Use `x <= 1` | Unverified because the guard splits P |
| Replace `<=` with `<` | Refuted, VM returns 0 for input 0 |
| Wrap 0 with original guard | Refuted, VM returns 0 for input 1 |
| Wrap the input for strictly negative values, reject zero | Refuted, VM returns −1 for input −1 |
| Reject negatives, then wrap zero on the second guard | Refuted, VM returns 0 for input 0 |
| Wrap −1 or the minimum Int | Refuted with that literal payload |
| Wrap 1 or the maximum Int | Verified even though distinct inputs can now coincide |
| Only errors | Vacuous, no successful witness |
| Reverse overlapping guards | Earlier bad arm becomes observable |
| Rename the input consistently | Verified after fresh resolution |
| Unsupported call, addition or comparison with the input on the right | Unverified |
| Unreachable constructor or structurally similar user-defined Result | Unverified |
| Skip zero, overlap zero, forge the positive lower bound or move the witness outside its interval | Rejected by the same partition check as the verifier |
| Wrong declaration or old image paired with changed source | Unverified |
| Remove the body, redirect a caller, change an operator, remove or reorder guards, replace a target, mask or operand | Rejected by `EvidenceTest.terls` while the intact pair remains accepted |

## In-memory certificate replay

Run `make proof-certificate-check`. The [driver](certificate.sh) runs six
cases for each producer with the matching checker. The native executable
calls the test directly. The VM uses `std.test.Fixture.run` to pass a
proposal from setup to a separately metered assertion. Only the candidate
crosses that boundary. The assertion obtains the request again and opens
a new project. Each VM run must report exactly one successful test, a
nonempty setup and zero trapped or unmetered steps.

[Certificate.terl](src/verification/Certificate.terl) separates the
trusted build invocation from the proposed proof.

1. The build supplies a `Request` with the project, library root, test
   image and declaration selector. The driver measures SHA-256 digests of
   the producer, checker, VM, fixture sources, standard library sources
   and image. Directory digests cover sorted relative names and contents of
   all `.terl` and `.terls` files. An unused library edit can invalidate a
   proposal. The caller must measure these inputs independently and keep
   them stable throughout the check. The Terlan API checks digest syntax
   and equality. It relies on the caller for the measurements.
2. `prepare` links the project, lowers it in test mode, compares the full
   encoded bytes, decodes the image and resolves the supported signature.
   Its opaque `Session` records linked paths and text, import edges,
   entry and platform boundaries, entry points, schema, target, limits,
   policy, contract, symbol interpretation and resolved identities.
   `refresh` re-reads the project through the frontend session where
   possible and lowers it again. `replay` always starts cold.
3. `capture` proposes an editable version 2 `Certificate`. The record includes all guard operands. Version 1 is rejected. `admit` uses
   the independent session as its authority. It checks metadata, graph,
   text, entries and bytes. It derives the five-variable symbol table
   from the current contract, interpretation, schema, address and build
   digests. It then repeats the independent path audit, kernel check and
   VM witness execution. A successful `Judgment` exposes its identity and
   witness. A diagnostic `Safe`, a prior witness or a matching digest alone
   cannot issue a judgment. A refutation or vacuous result also fails
   admission.

The record allows at most 128 modules, 128 entries, 2 MiB of linked text,
2,048 import indices, a 1 MiB image, 33 ordered edges, 16 guard records, four assumptions
and zero axioms. Byte limits are 4,096 per path, 1,024 per entry name,
512 for the symbol key, 256 per declaration string and 128 per policy
string. The [kernel](../../std/proof/README.md#in-memory-limits) checks
both symbol keys, limits the proof and each explicit formula to depth 32
and charges a shared 256-node budget before inference. These checks
apply to typed values already in memory. Construction and file discovery
remain separate obligations. There is no serialized certificate reader
or verdict cache.

[CertificateTest](CertificateTest.terl) checks intact replay, a refreshed
project, altered identities, incomplete and oversized evidence, and
malformed proofs. Owner-only and import-only comment edits retain the
same image and callable address. Each requires a new association and
rejects an old proof with only its metadata replaced. Changing the guard
to `< 0` preserves the address but changes the image. Even a newly captured
candidate for that body fails admission. A separate [client](../../tests/fixtures/proof/ForgeJudgment.terl)
tries to manufacture the judgment directly.

## Checking the owner module

`make proof-owner-check` checks the owner of the selected declaration in
the same linked project and decoded image. Its claim is that **each
successful introduction of the selected alias by an admitted owner body
has a positive signed payload**. An admitted body accepts just an integer.
Consequently no caller can inject an existing opaque value as an argument
to these bodies. The claim excludes other modules, values fabricated by
the host, deserialization, foreign code and other compilations.

[Introductions](src/verification/Introductions.terl) uses the linked
declaration roots **before** reachability pruning, then checks the final
call table and the decoded functions. The admitted module has a single
import of the platform Result module, one exported opaque integer alias,
one exported constructor clause from the supported fragment and up to 32
direct forwarders. The owner has at most 512 syntax nodes and the test
image has at most 128 functions. An additional dependency, declaration
form, annotation, default, overload or generated function blocks admission.

| Owner site | Evidence required |
|---|---|
| Parameter or error return | The parameter and error payload have integer type. Neither operation creates an opaque value. |
| Constructor success | Each source wrap resolves to the selected alias and matches a decoded operand. Every success leaf appears in source order, including shadowed leaves. The constructor audit proves the obligation for every selected path. |
| Forwarder | The result type is the same nominal Result with the same arguments. The sole expression calls the selected clause on the bound integer. Its emitted body contains exactly the local and the direct tail call, with the expected target, slot and mask. |
| Any remaining root, call or function | Unverified. Check the complete definition, site and function counts. Every supported function needs its own body. |

For a call with input x, a forwarder reads its own parameter once, calls
the checked constructor with x and returns its result unchanged. Therefore
a successful result has the constructor's payload. In the constructor,
the only instruction that wraps a representation is an operand of Ok.
Ordered selection either excludes that leaf or gives it the verified
positive payload. This is a written argument for the checked fragment.
It assumes faithful parsing, resolution, code generation for the matched
operations and the stated VM behavior.

`inventory` returns a report or a typed obstacle. The report is editable.
`admit_owner` compares the complete ordered report with the current
session and replays the constructor certificate. Only then can it return
an opaque `OwnerJudgment`. `coverage` exposes the bound constructor result
and inventory. A failed owner check does not revoke a separate constructor
judgment.

[The gate](owner.sh) runs both producers. A direct raw return and a
return of `Ok(0)` must fail with `lower.type` before image emission.
The diagnostic and source span must agree across both producers and
whether the client calls the function or leaves it unused. An unused
valid forwarder leaves the original image unchanged and has no body to
certify. A live direct forwarder passes. An extra indirect helper and an extra import block the
claim. The [damage test](OwnerTest.terls) deletes a body, redirects a call,
adds an unlisted function and replaces the forwarding call in an isolated
copy by `Ok(wrap(x))`. The last mutation is encoded, decoded and executed
at x = 0. It returns payload 0 with the original constructor intact.
All four changes are rejected. A separate [client](../../tests/fixtures/proof/ForgeOwner.terl)
tries to manufacture the aggregate result.

## Trust and limits

| Subject | Evidence and remaining assumption |
|---|---|
| Propositional derivation | Executable kernel replay and [written induction](../../std/proof/README.md). Kernel implementation and owner opacity are trusted. |
| Integer facts and bridge | Independent sign analysis and kernel replay check the proposed translation. The audit implementation, fixed interpretation and signed comparison semantics remain trusted. |
| Subject identity | Both passes rely on the same decoder, resolved declaration and nominal identities. The audit checks operands within that subject. Correct frontend resolution and the link to the original source remain assumptions. |
| Typed program and artifact | Fresh linking, reachable-body lowering, encoding, byte comparison and decoding. Input discovery, standard library identity, the selected VM schema and source-to-lowering fidelity are trusted. |
| Execution | Concrete VM witness replay. VM semantics, integer representation, scheduler and host are trusted. No universal simulation theorem. |
| Scalar correspondence and fusion | [Selected binding edges, branches and local operations](../../docs/compiler/calculus/RESOLVED_SCALARS.md) agree with a source evaluator and VM execution. The fusion check also uses suspended lowering and a reconstructed unfused program. It trusts the arena, operand identities and execution model. |
| Certificate | Replay checks the in-memory proposal. The caller, digest measurements, stable input snapshot and opacity of the session and judgment remain trusted. |
| Owner boundary | Executable inventory and written argument for a closed module. Trust complete linked roots, final call tables, owner identities and the absence of external introduction mechanisms in this fragment. |
| Compiler production | Two compiler executions, common sources and seed. The build chain, file snapshot and tool identities remain trusted. Self-hosting supplies no independent soundness theorem. |

Linking checks known arities and the resolved opaque return mismatches
above. Other contextual conversions can still depend on reachable-body
lowering. See the [typing specification](../../docs/compiler/TERLAN_CORE_TYPING_SPEC.md#monomorphic-opaque-construction-t-opaqueconstructor).
These are executable checks and written arguments. No machine-checked
soundness theorem is claimed.

## CI

The [proof workflow](../../.github/workflows/proof.yml) can be dispatched
or called from another workflow. Set the repository variables
`TERLAN_SEED_URL` to an HTTPS seed archive and `TERLAN_SEED_SHA256` to
its independently trusted SHA-256 digest. The existing build verifies the
archive before bootstrapping. Missing configuration or a failed seed check
fails the job. No releases or external services are needed for a local
`make proof-check` on an already built checkout.
