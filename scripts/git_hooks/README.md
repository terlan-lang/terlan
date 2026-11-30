# Local commit validation

Run `bash scripts/git_hooks.sh install` once in each checkout. Installation sets
the checkout-local `core.hooksPath` to `.githooks`; existing custom hooks require
integration first. Git does not activate hooks automatically when cloning.
`bash scripts/git_hooks.sh check` runs the same checks without committing.

For every failure fix, record the failing input and expected behavior, the
confirmed cause, why existing checks missed it, and the preventive change.
Add a behavioral regression at the owning boundary and run it locally before
pushing. Where practical, demonstrate that it fails against the broken behavior
and passes after the fix. Wire cheap checks before expensive compilation and
exercise producer/consumer boundaries with the real contracts. Updating an
expected value, regenerating a baseline, or retrying CI alone does not prevent
recurrence. Keep unresolved causes and validation limits explicit.

Release commits must run the staged-source hook. Do not use `--no-verify` for
release work. The hook is a bounded admission gate, not a release suite: it
checks changed formatting, readability, grammar-derived artifacts, inventory,
and shell syntax in parallel, with a default 60-second budget. Every gate logs
its duration and writes a content-addressed receipt only after success. The
deferred candidate plan refers to those admitted receipts instead of scheduling
the same work again. Compiler, runtime, proof, browser, platform, and publication
owners execute later in the same selected candidate graph.
Parallel compiler invocations receive separate output and interface-cache roots;
no gate can delete or replace another gate's artifact in a clean checkout.

Commit admission uses the newest locally built `terlc` for Terlan scripts and
source checks. This does not certify that compiler. Candidate validation builds
and tests the staged compiler and binds its evidence to the exact source
revision. Functionality is therefore available for self-hosted orchestration
without conflating script execution with compiler proof.

When validation shares a Cargo target with the working checkout, the hook
invalidates workspace fingerprints before building and again on exit. Cargo can
otherwise retain dep-info pointing at the other checkout and report a changed
compiler as fresh. Registry dependency caches and existing executables remain
available. This is a bootstrap operation, so its small Node helper runs before
trusting a compiler from that target; the build planner remains a Terlan script.
`node scripts/git_hooks/cache_test.cjs` exercises actual Cargo builds in two
checkouts sharing one target and verifies both source changes are compiled.

Native binding changes run `make native-binding-consistency-check` with the
staged debug compiler before optimized builds. This includes C/C++ metadata,
deterministic libpq regeneration, both compiled helper protocols, and bounded
transport regressions. Generator, shared protocol, ABI, reviewed package, fixture,
syntax and dependency changes select this gate. Private framing implementation
text is not an ABI contract: compiled helper tests enforce frame bounds,
chunking and request correlation. Command-owned generator changes run the
targeted `commands::` suite rather than the full workspace. The same Make gate
is available for focused feedback before staging changes.

Build-plan limits have one definition in `RepositoryValidation.terls`. Make
delegates report admission to that typed validator; shell and Rust integration
fixtures verify dispatch and failure propagation without copying policy numbers.

Reviewed `.typi` API summaries remain source baselines. Their `.typi.deps`
companions are disposable compiler caches: standard-library loading, generated
binding review, and release payloads do not require them. `make
stdlib-build-interfaces` writes to `target/stdlib-interfaces` by default. To
refresh reviewed APIs deliberately, pass
`TERLAN_STDLIB_INTERFACE_OUTPUT="$PWD/std/summaries"` and review the semantic diff.
Normal incremental compilation still validates source, dependency and syntax
identities before reusing its own cache.

Source-authority fixtures must prove that their intended mutation occurred.
Integer formatting exposed HTTP tests whose string replacements silently stopped
matching grouped literals. Native source tests now replace one numeric token by
value, preserve strings and comments, and reject missing or ambiguous matches.
When inference allocates fresh variables, a substitution can introduce a nested
union; substitution must flatten its members while preserving their order.
Regression checks cover contextual generic results, incompatible alternatives,
layout order and repeated substitution. Focused parser and formatter checks had
not exercised these native integration cases; the full compiler gate caught them.

Integer separators added a `DecimalDigits` EBNF rule while the reviewed grammar
summary still counted the previous rules. Reduced manual checks missed its
existing Rust golden test. The Terlan EBNF validator now also checks the canonical
summary's rule count, rejects malformed fixtures, and runs immediately after the
debug compiler plan when grammar inputs change, before optimized builds. Its
self-test covers stale counts; the hook regression verifies that this failure
stops early.
The syntax lane retains the full Rust summary comparison.

Proof baselines must consume a current lane seal. A retained local gate and lane
report still named an earlier parser-proof result after the replay reports had
been refreshed. The local baseline check trusted that seal, while CI rebuilt it
and rejected the aggregate record. Proof validation now checks
the track, replay, gate, and lane reports agree and that replay digests match
the proof files. Stale seals fail before a baseline can be checked or recorded.
The baseline gate, also used by precommit, runs regressions for stale families,
replay outcomes, missing lanes, and changed proof behavior. Review age
remains informational and does not change seal identity.

Commit messages must contain one nonempty line of at most 50 characters. Put
detailed explanations in the code, documentation, or pull request. Git's
`commit-msg` hook checks the message after it is collected; long subjects and
message bodies reject the commit. Editor-generated Git comments are ignored.
Run `bash scripts/git_commit_message_test.sh` to test this policy through real
commits in a temporary repository.

The hook reads the Git index, checks whitespace, and exports its exact tree into
an isolated clone at `target/git-hooks/source`. Its Cargo build cache lives at
`target/git-hooks/build` (or the supplied `CARGO_TARGET_DIR`). It never stashes,
resets, stages, or cleans the working repository. Partial staging, deleted and
renamed paths, and the alternate index used by `git commit --only` are supported.
Changes to the real index or HEAD during validation reject the commit. Checks
that alter tracked snapshot files also fail; fixes must be reviewed and staged.
The hook also shares the repository-wide publication lease used by
`make publish`. A publication wait therefore blocks commits from every local
worktree until its exact candidate is submitted or the publisher exits.

The Cargo resolver cache defaults to `target/git-hooks/cargo-home`, keeping
unrelated packages in the global Cargo cache out of staged validation. An
explicit `CARGO_HOME` is honored; relative paths resolve from the working
repository root. The default cache persists between commits.

Release-contract changes build the optimized compiler once without unrelated
release binaries, then reuse it for the expensive Terlan checks. Repository
validation produces and verifies its build-plan report in one synchronous
invocation. Its compiled TVM is cached by the exact compiler, standard library,
and validator sources; that completed entry is not compiled again by the later
changed-Terlan-source lane. Changed declaration-based Terlan tests also enforce
100% declaration coverage.

Changed Terlan sources and `.terls` entries are passed to one ordered
`terlc check` batch. The compiler groups files by their owning project, prepares
each source graph once, and checks only the changed modules and entries without
linking native images. Bash only collects paths; Terlan owns project discovery,
dependency resolution, and validation. A changed `terlan.toml` checks the
project directory itself, so `terlc` resolves every configured
`[build].source_roots` entry; the hook never assumes a `src` layout.

Commits that change Rust dependency or toolchain inputs run `make
rust-security-audit-check` against the staged lockfile and the current RustSec
database, with warnings denied. Scheduled and release checks retain the
independent current-advisory scan when dependencies are unchanged.
Install the pinned auditor with `cargo install cargo-audit --version 0.22.2 --locked`.
Missing tools, database download failures, and audit findings stop the commit
before compiler builds begin.

Node manifest or lockfile changes run `make node-security-audit-check` against
every repository `package-lock.json`. Moderate-or-higher npm advisories,
registry failures, and lockfile drift therefore stop locally before the
corresponding release and scheduled security workflows run the identical
target.

Hosted changed-scope compiler validation delegates both dependency audits to
the parallel `Locked dependency security audit` job. That job installs the
pinned auditor and owns the identical Rust and Node targets once per workflow;
the compiler job does not replay them after its expensive test lanes. Local
full hooks never enable this delegation and continue to run both audits.

Proof-owned changes generate fresh proof-lane and semantic-kernel reports and
validate their candidate-bound semantics with the staged compiler before their
focused proof tests. Dependency inputs such as `Cargo.lock` and all proof
slices are validated directly; no manually refreshed evidence digest is used.

A Make bootstrap regression runs when its Make or bootstrap inputs change and
checks that the artifact-budget validator survives cleanup of disposable
`_build` output before its later release gate runs.

Changes that can affect shipped Rust executables build the canonical release
executables and check their combined sizes against
`docs/quality/BUILD_ARTIFACT_BUDGET.json`. The hook materializes each required
release profile once and reuses it for size, reports, summaries, proofs, and
release-contract consumers. Unchanged executable inputs select no release
build.

The 0.0.10 compiler, VM, native worker, and test orchestrator originally
measured 134,384,008 release bytes after concrete imported-generic layouts and
source-visible process teardown operations were added. Persistent checked-CoreIR
reuse then increased the aggregate. Equivalent stripped local builds measured
about 135.26 MB in the hook target and 135.91 MB in the primary target; a clean
GitHub runner independently exceeded the 129 MiB limit. The reviewed ceiling is
therefore 132 MiB (138,412,032 bytes), leaving a small portability margin while
still detecting material growth. Failures print the measured and allowed totals
so future increases can be diagnosed directly.
The existing ratchet policy still requires three comparable measurements before
lowering the ceiling and a new reviewed rationale before any later increase.

The full clean-build timing and artifact-footprint measurement remains a release gate.
After this size check, Terlan compilation, formatting, summary checks, and browser
fixture generation use the optimized compiler already built from the same staged
sources. Rust tests and semantic runtime oracles retain their debug builds.

Standard-library API changes check the release manifest against the staged
sources, including typed consumers for JavaScript bindings and opaque
constructor types.

Every nonempty commit checks changed Rust formatting and runs the retained-source
inventory. The typed planner records affected artifact owners and focused test
lanes, but commit admission does not execute those expensive owners. The same
plan feeds candidate validation, where exact input/tool/output receipts permit
reuse. Release
publication additionally builds all JavaScript binding consumers with Terlan
and executes the complete Playwright suite in Chromium, Firefox, and WebKit.
Module filters are cleared; missing browsers, skipped cases, expected failures,
retries, and incomplete reports reject publication. The paired
service runtime is required by executable service-package tests. This requires Git, Bash, the
pinned Rust toolchain with rustfmt and Clippy, Make, and the compiler's native build dependencies.
The debug planner uses the `quality-tools` feature superset so Rust report
validation reuses the same `terlan` library build instead of alternating two
feature graphs between consecutive commits.
The first run compiles a fresh cache and can take several minutes. Later runs
reuse it. The Terlan planner selects additional checks:

Install the pinned browser test dependencies and browser binaries once:

```sh
npm --prefix tests/js ci --ignore-scripts
(cd tests/js && npx playwright install --with-deps chromium firefox webkit)
```

The browser matrix runs once for the exact clean commit admitted by `make
publish`. Its compiler, sources, and generated artifacts come from that
validated release candidate. Reports and failure traces are under
`target/js-browser/`. Release-candidate source and report checks run before the
browser matrix, so stale generated reports fail before recompiling the browser
fixture corpus.
Successful JavaScript and Playwright runs are content-addressed by their
tracked sources, browser configuration, runner, exact `terlc` binary, Node, and
npm. Repeating the gate with identical inputs reuses that evidence before
dependency installation or browser startup. Set `TERLAN_TEST_FORCE_RERUN=1` to
execute the matrix deliberately; `terlc clean` and target cleanup remove local
result caches.
The browser server selects a free port by default. Set `TERLAN_JS_TEST_PORT`
to request a specific port; `0` selects an available port automatically.

Typed CSS changes also regenerate-check all 752 specification-derived bindings,
check their types in bounded batches, execute native value tests and negative
fixtures, and build the browser stylesheet fixture through Lightning CSS.
The hook installs the pinned CSS and web toolchains for this gate. Standard-library
summary generation batches the independent CSS property modules separately.

| Staged changes | Local checks |
| --- | --- |
| Grammar/parser inputs, Lean proofs and metadata, compiler/runtime specifications, standard-library inputs, native-boundary sources, or proof validators | Check grammar parity and replay the complete Lean proof track against the staged snapshot; requires the pinned Lean toolchain and, on Linux, Bubblewrap |
| Rust source or compiler/grammar inputs | CI's `rust-clippy-check`: workspace binaries with default and all features, warnings denied |
| Rust source | Check formatting only for changed handwritten `.rs` files; formatter or toolchain configuration changes check every tracked handwritten Rust source. Generated NativeBoundary Rust is checked by its freshness gate. |
| The above inputs, checked Rust quality reports, or their validators | Enforce Rust size and test-layout rules; regenerate AST and Cargo metadata evidence; check API-boundary inventory and dependency-impact report without updating tracked files |
| Rust/compiler/grammar inputs, stdlib sources and summaries, or summary generators | Check native and JavaScript/DOM summaries against temporary regenerated output; requires Node/npm |
| Compiler syntax, grammar, shared syntax corpus | Syntax suite, phase-contract goldens, Tree-sitter checks |
| Other compiler source | Compiler suite and phase-contract goldens |
| Phase-contract fixtures alone | Exact phase-contract golden test |
| Compiler command Rust source | Owning command-module tests (with a `commands::` fallback); artifact size only when its inputs changed; repository-wide Rust documentation is release validation |
| Rust boundary-audit source | Boundary-audit crate tests and report validation |
| Other Rust source | Workspace tests, including binary and integration targets |
| Cargo manifests/lockfile, Rust toolchain/config | Compile every workspace target without rerunning unchanged tests or unrelated native-binding suites |
| Isolated bootstrap Makefile or hook runner | On Linux, run the real sandbox bootstrap integration suite; requires Bubblewrap and working user namespaces |
| Root Makefile and other Make fragments | Validate the release/build contract without rerunning unrelated Rust suites |
| Other `tests/fixtures/` inputs | Workspace tests; negative fixtures are validated by their owning tests |
| Typed CSS library, generator, bundler, or validation script | Complete typed CSS generation, type, native-value, rejection, and browser-build checks |
| Terlan source and manifests | Lint and format only changed Terlan files; build affected packages with their configured source roots; check standalone files; run changed or adjacent `*Test.terl` files |
| Editor source | Tree-sitter package, generation, and corpus checks; requires Node/npm |
| GitHub workflows/actions | Pinned, checksum-verified actionlint release |
| Shell scripts/hooks | Bash syntax checks |

Successful Rust report checks are reused only for an exact staged Git tree,
which owns all report producers and validators, plus the selected Cargo and
Rust compiler identities and executable bytes.
Recording a regenerated dependency-impact report preserves the four independent
report receipts. After the generated report is staged, the retry executes only
its dependency-impact check rather than rebuilding every unchanged report. The
Rust boundary producer still rematerializes its disposable structural input in
the fresh staged checkout before that validator runs.
The compiled Terlan report validator keeps its incremental summaries in the
hook-owned Cargo target rather than the disposable staged checkout. Its modules
therefore survive retries while `terlc` still validates their source and
dependency identities.
The hook stores a two-line, content-addressed receipt outside the disposable
snapshot and rejects malformed receipts. A failed check never seals a receipt;
set `TERLAN_TEST_FORCE_RERUN=1` to deliberately repeat an identical result.

Successful affected Rust lanes also receive content-addressed receipts. Their
input includes the exact staged tree, lane, build environment, and Rust
toolchain, except for the dependency-impact report that the preceding producer
may regenerate. A staged retry therefore does not repeat an already-passing
compiler suite merely because that generated report was added.

Affected tests run before proof evidence and Clippy. A failing changed-code
test therefore stops admission before those expensive feature graphs are
built, and a focused test repair does not discard completed proof or lint work
that never needed to run for the failing candidate.

The shared Rust harness also retains per-phase receipts so a late failure does
not replay every earlier library partition. Phase results remain provisional
until normal closeout, or until a failed suite rechecks its complete admitted
source, executable, compiler, toolchain, configuration, and metadata inputs.
Only then are exact phase definition, thread policy, and selected-test evidence
published atomically. Changed inputs, malformed receipts, or forced reruns
execute the phase again.

Receipt identities bind semantic inputs, not where validation happened to put
them. Report and receipt destinations, checkout locations, and compiler, VM,
or worker routing paths do not invalidate a result. The selected executable
bytes are admitted and checked separately. Compiler, VM, and worker snapshots
share one content-addressed directory with stable filenames so runtime
adjacency contracts do not depend on mutable build outputs.

Owning workflow, hook-policy, and release-contract gates record the Terlan
sources they already compiled. The generic Terlan lane treats that record as
terminal and does not rebuild, reformat, or retest those files.

Queued Terlan source admission runs before native test images, broad repository
work, and platform gates. Source-only paths sharing a project execute in one
`terlc check` process so interface loading is paid once; after that, affected
Terlan tests run as project-scoped units. A source with an executable owning
test is not checked a second time first. Successful check and test units receive
content-addressed receipts
bound to the compiler, command, project inputs, standard library, and local path
dependencies. Receipts live outside the disposable staged checkout, survive a
later gate failure, reject corruption, and are replaced only after a successful
rerun. Set `TERLAN_TEST_FORCE_RERUN=1` to bypass them deliberately.
Project compiler caches have a separate compiler-and-project identity so a
small source or test edit reuses unchanged module artifacts without granting a
validation pass. Exact-content receipts remain the only source of gate reuse.
The admitted candidate compiler identity is derived from its staged inputs
rather than its current executable bytes. Cargo may relink the same compiler
sources while switching feature profiles; this no longer invalidates successful
Terlan units. A merely compatible external bootstrap compiler remains bound to
its executable bytes.

For Terlan files, Git plumbing compares the staged bytes with the staged
compiler's formatting of the same file at the commit's original base. Exact
matches still receive formatting and type checks, but do not launch changed-file
tests or external integration gates for layout-only edits. New files, invalid
originals, and any other source changes retain their selected tests. This does
not affect other planned lanes; the complete Playwright matrix remains a
mandatory publication gate.
Script entries outside a package's source roots use package-aware builds so
their imports resolve with the same configuration as normal compilation.
Run `TERLC=target/debug/terlc bash scripts/git_hooks_formatting_test.sh` to check
this comparison with the real formatter; the hook runs it with its staged compiler.
Workflow-contract script and test compilation use compiler-owned caches under
the persistent hook Cargo target, so changing workflow YAML does not rebuild
the unchanged platform validator from an empty staged-checkout directory.

The larger Rust fallback can take as long as the local workspace suite. The
focused suites do not prove all dependency impacts, all editor packages, every
Terlan consumer, cross-platform behavior, sanitizers, or release
readiness. CI and the release gates remain authoritative. Hooks can be bypassed
by Git options, so they are local feedback rather than a publication attestation.

Before pushing a release candidate, run `make release-candidate-check` against
the candidate source on a supported local host, plus the applicable native and
sanitizer checks. A missing dependency, network failure, or sandbox restriction
is a blocked check, not a pass. Complete available local validation before
starting GitHub Actions; hosted platform jobs cover environments unavailable
locally.

`scripts/git_hooks_test.sh` tests Git isolation with small temporary repositories
under `target/`; CI runs it in source preflight. The planner tests run with
`terlc test scripts/git_hooks/src/git_hooks/PlanTest.terl` and are executed when
hook policy changes. Bash owns only Git plumbing and command execution; the
selection policy lives in `src/git_hooks/Plan.terl`.

Missing tools and failed or empty Rust test selections stop the commit. Test
output identifies the failed gate. Review and stage golden updates explicitly;
the hook clears `TERLAN_UPDATE_PHASE_GOLDEN` and never accepts automatic repairs.
The staged-validation lock uses `flock`, so the kernel releases it when a
validation process exits or is killed. Concurrent invocations fail without
touching the active snapshot, and interrupted runs need no manual lock cleanup.
Filenames containing newlines are rejected.

Rust report checks compile the staged validator once with the canonical optimized
compiler, then execute every report check with its paired VM.

Preparation owners launch isolated commands with `env -i`. Their original
allowlist discarded explicit Cargo resource settings, which silently restored
incremental caches and larger debug profiles in nested proof commands. Owners
now preserve `CARGO_TARGET_DIR`, `CARGO_INCREMENTAL`, `CARGO_BUILD_JOBS`,
`CARGO_PROFILE_DEV_DEBUG`, and `CARGO_PROFILE_TEST_DEBUG` when supplied, and bind
the admitted values to their existing environment fingerprint. Unset controls
retain Cargo defaults inside preparation owners. The staged Git hook itself
defaults `CARGO_INCREMENTAL` and `CARGO_PROFILE_DEV_DEBUG` to `0`: its shared
ordinary artifacts remain reusable, while checkout-specific incremental caches
and disposable compiler-test debuginfo cannot consume tens of gigabytes before
the workspace lane. Explicit diagnostic overrides remain supported. Regressions
verify both hook defaults and the actual isolated child controls before the
proof baseline runs.

Browser preparation saves every consumer compilation result and rejects failed
or terminated compilations before starting Playwright. Previously a shared
compiler failure still launched the entire browser matrix. The shipped Array
consumer now has a Rust regression that compiles and executes its empty and
nonempty conversions; empty literal lists preserve their contextual element
type without accepting casts from arbitrary dynamic lists.
