# Terlan 0.0.11 executable roadmap

Status date: 2026-12-12

## Outcome

Terlan 0.0.11 makes compiler development sustainable. Bounded compilation
performance, compiler correctness, and predictable publication are production
release requirements. Self-hosting continues in parallel as experimental work;
it is not a build, commit, release-candidate, or publication prerequisite.

## Language consistency and inference

Treat 0.0.11 as a consolidation release. Finish existing contracts, remove
duplicate forms and verify behavior in real consumers. Keep the existing
compiler performance, runtime, ownership and publication gates. Use the
[five language proposals](../language/RECEIVERS_AND_INFERENCE_PROPOSALS.md)
for examples, migration rules and detailed acceptance checks.

- [ ] **Constructor parity in Turlo.** Reproduce the following with an
  importing application and run the generated VM code. Keep the existing
  negative scope and row-type checks in Turlo's `tests/Models.terls`.
  - Move the parameters of `DatabaseRules.bind` into a `Checks[ScopeKey]`
    constructor. Preserve the `JsonEncodable[ScopeKey]` constraint through
    encoding. The constructor currently reports an interface arity error.
  - Use a `Target[Scope, Key, Record]` constructor with the signature of
    `turlo.orm.Joins.target`. A generated mapper passing its nullable row
    decoder encountered `Binary` in place of the record. Omitting type
    arguments exposed a mismatch between local and qualified record names.
  - Use a positional `Scope[Input, Local]` constructor for both request and
    job lifetimes in `tests/Scopes.terls`. Native lowering reported that
    `turlo.Scopes.Scope/2` had no admitted layout. The named field form
    executes both cases.
  - Resolve calls between distinct arities of a constructor inside its own
    body. Delegating from `Reply(shape)` to the four-argument constructor
    triggered named struct field diagnostics.

- [ ] **Contextual inference.** Resolve direct union alternatives through a
  unique applicable trait contract. Preserve concrete receiver results through
  grouped bindings and native lowering. Execute the literal Unit, Some and None
  regressions, reject ambiguous and incompatible calls, and check providers
  independently of their consumers.
- [ ] **Implementation owners.** Keep `trait Validate[T]` and derive its
  receiver argument from `impl Validate for Interval`. Require the explicit
  receiver `(value: Interval)`. Verify direct, imported and generic targets.
  Preserve independent arguments and cross-type conversions. Reject conflicting
  receivers and redundant owner arguments.
- [ ] **Standard receivers.** Inventory public operations, migrate duplicate
  call forms and document intentional free functions. Verify intrinsic
  selection, evaluation order, persistent snapshots, explicit disposal and
  mutable receiver write-back in std and first-party packages.
- [ ] **Redundant declarations.** Remove repeated binders when the receiver
  already supplies them. Compare normalized signatures, bounds and call
  identities before and after each edit. Preserve explicit evidence where
  inference is ambiguous. Record breaking arity changes and migrate callers.
- [ ] **Grammar discipline.** Use the executable EBNF as the single grammar.
  Declare callable bounds once in square brackets, as in `[T: Validate]`.
  Reject both angle-only and split parameter lists. Verify source, generated
  interfaces, bindings, formatter round trips, std and downstream consumers.
  Preserve ordinary comparison operators and the order of trait arguments.
  Apply the proposals through existing type positions and call forms. Require
  a distinct semantic need, parser checks and formatter round trips for each
  syntax change. Confirm semantic changes reuse generated parser artifacts.

Close each item against the exact release candidate. Record the compiler
revision, positive and negative checks, affected consumer results and any
public migration in the release evidence. See the [square-bracket migration
checks](evidence/SQUARE_GENERICS_2026-12-13.md) for the initial parser
and consumer results. The [session replay measurements](evidence/SESSION_REPLAY_RUNTIME_2026-12-13.md)
track the separate runtime and elapsed-time gates.

### Import diagnostics

- [ ] Report each conflicting type binding once. On 2026-12-15 the local
  0.0.11 build of `terlc check` emitted the `duplicate imported type name 'Scalar'`
  diagnostic twice at the same span in a minimal reproduction of the Qwen3
  conflict. Define `probe.Scalar` with public type `Scalar` and function
  `from_int`, and `probe.Tensor` with public types `Tensor` and `Scalar`.
  The selective import `import probe.Scalar.{from_int as scalar_int}.`
  retains the provider's primary type. The default import
  `import probe.Tensor.` also brings its public `Scalar` into scope.
  Verify that this pair and the explicit conflict using
  `import probe.Tensor.{Scalar}.` each produce one diagnostic identifying
  both providers. Keep `import probe.Tensor.Tensor.` as the passing case.

  The December 15 baseline CLI (`15d52861de02`) reproduced the duplicate
  in file and directory checks. Importing a conflicting primary type
  through its owner, a default import or a wildcard produced four messages
  at one span. The resolver registered the owner twice and type checking
  repeated both errors. Directory manifests also assigned the same
  diagnostic to two phases. Repeat the checks on the pinned release build.

  - [x] Candidate tree `d6f0e6ce69b7` passed 159 focused tests twice with
    temporary files outside Git. CLI `a1bec6cd8488` passed 12 text checks
    and 48 JSON checks across file and directory inputs, with and without
    phase manifests. Each conflict names both providers once at each
    affected site. Independent body errors survive, qualified imports and
    distinct aliases pass, and manifests attribute conflicts to resolution
    alone. Conflicts skip CoreIR and report a zero hash. Reproduce with
    `_validation/specialization-ownership-2026-12-15/import-conflict/matrix.py`
    in the parent workspace.

  - [x] Isolate the checked-cache fixtures. With a temporary directory
    inside Git, the fixtures shared implementation payloads with the outer
    repository. Tree `73e4f86fc9f6` passed the same 34 tests inside and
    outside a checkout. Both CLI probes preserved the payload timestamp
    on a repeated check. See `import-conflict/cache-fixture/isolated`.

### Inline HTML templates

- [ ] Support a typed property block followed by `-> html { ... }.` so a
  small component can live alongside its declaration. Keep the existing
  `template Name from "./name.terl.html" { ... }.` form for separate files.

```terlan
template StockList {
    products: Live[List[Product]],
} -> html {
    <ul>
        <li ng-repeat="product in products">
            {product.name}: {product.quantity}
        </li>
    </ul>
}.
```

Inline HTML already exists as [HtmlBlockExpr](../grammar/TERLAN_SYNTAX_SPEC.ebnf#L166)
in expression positions, including function bodies and script bindings.
Extend [TemplateDecl](../grammar/TERLAN_SYNTAX_SPEC.ebnf#L132) to accept
that existing block after the property list and arrow. Reuse the HTML
parser, type checking, escaping and lowering. Preserve
source locations in the enclosing Terlan file. Verify formatter round trips,
nested interpolations, malformed markup and matching rendered output for an
inline and external template with the same content.

Test the language feature independently with a plain `title: String` and
`<h1>{title}</h1>`. The StockList example also needs Turlo's proposed
`Live[T]` and AngularTS repeat-scope checking. Neither belongs in the
inline template grammar.

- [ ] **Native inline HTML execution.** A 0.0.11 development build checked
  `heading(title: String): Template.Html -> html { <h1>{title}</h1> }.`
  but running a script that prints `heading("Example").to_string()` failed
  with `native_ir.unsupported_application_function` and
  `missing-core=HtmlBlock`. A script-local `let` binding also failed.
  Exercise both paths through native execution and compare the escaped
  result with the external template form.

## P11-1: Bounded compiler planning

Observed pre-0.0.11 baselines range from 22 to 125 seconds and 0.50 to 3.13
GiB for equivalent focused/root gates, about 7 GiB for aggregate core
coverage, 9.3 GiB for multi-native planning, and 8.6 GiB for a cold compiler
build. An isolated generator-model coverage gate completes in 10.6 seconds
while the same crate connected to the monolithic compiler library takes 63
seconds. These measurements make dependency-graph breadth and native
planning—not test execution—the first optimization target.

A focused manifest/parser source check on the application dependency graph took
63.39 seconds and 454 MiB peak RSS on 2026-11-26. The checked source is not the
workload: this is a compiler package-discovery, interface-loading, or trait-
lookup performance defect. Source-only checking has its own stricter contract
and cannot inherit the native image budget below.

A Mario-triggered `validation-union` release-toolchain build on 2026-12-12
terminated after 9:33.70 at 10,949,268 KiB peak RSS. The command built
`terlc`, `terlan-vm`, and `terlan-native-worker` together and ultimately failed
under `-D warnings` because PostgreSQL batch/transaction methods and driver
variants were unreachable in that feature graph. Cargo continued waiting for
parallel compilation after emitting those diagnostics. This is both a feature-
closure correctness issue and a resource-budget violation: an invalid candidate
must reject before compiling and retaining an approximately 10.4-GiB graph.

A later successful `validation-union` release-toolchain build of the same three
binaries took 4:12 and 7,112,760 KiB peak RSS before a two-test Mario fixture
could begin. It stayed just inside the five-minute latency budget but exceeded
the 4-GiB release-candidate memory ceiling by roughly 3 GiB. The subsequent
fixture rejected the same-named opaque constructor, so the complete command
ended at 4:14.25. Evidence is retained at
`target/roadmap-0.0.11-mario/core-bar-interval-release-c2b49a8a.log`.

A second warm `terlc check src` of Mario's 15-source moving-average package,
with no source changes between checks, still took 1:00.31 at 313,148 KiB peak
RSS on the frozen schema-v9 SPY compiler
`6d3d463f39d5fd604e8d719154efb0291573aaa9902ddbe9d8eaab513c0a9605`.
This independently violates the warm focused-source budget even though no
native image or test harness is requested. Exact timing output is retained at
`target/roadmap-0.0.11-mario/moving-average-check-frozen.log`.

Mario's source-only `core-check` now overflows the `terlc-command` stack while
checking `packages/trading-core/src`. A first unchanged-graph run remained
CPU-bound for roughly ten minutes before overflowing; an exact warm
reproduction failed in 1:33.61 at 329,568 KiB peak RSS with signal-derived
status 134. The latter used development compiler artifact
`d9ba882a4ee026593d2a0e90b330e995208dced80a72699563a0e83df8c29576`
built from HEAD `245944b12`. This is source checking only: no native planning,
linking, or tests are involved. Exact output is retained at
`target/roadmap-0.0.11-mario/core-check-stack-overflow-latest.log`.

Checking one new 50-line Mario failure-vocabulary module by explicit file path
took 1:58.08 at 401,884 KiB peak RSS on development compiler artifact
`8822219bedc50e87c74a3fa9c34506afdc92a1cd24aa6cf3bf677de7eb51f4a4`
from HEAD `245944b12`. The file contains two declared atom tags, one two-case
closed union, and two constructors; it has no generic functions, recursion,
native calls, or tests. The command emitted no phase progress during the
CPU-bound check. Exact timing is retained at
`target/roadmap-0.0.11-mario/session-market-observation-failure-check.log`.
An independent explicit check of the new 34-line `SessionLifecycleFsm` trait
also succeeds only after 1:40.42 at 364,864 KiB peak RSS. That file declares
one three-method trait and has no implementation, recursion, native call, or
test; its timing is retained at
`target/roadmap-0.0.11-mario/session-lifecycle-fsm-check.log`.
An explicit check of Mario's new basis-indexed session-close moving-average
adapter also remained silent and CPU-bound for 1:57.13 at 378,012 KiB peak RSS,
despite selecting one source file and its already checked dependency closure.
This larger generic consumer taking effectively the same wall time as the
minimal failure union strengthens the finding that fixed closure/frontend
work, rather than source size alone, dominates focused checks. Evidence is at
`target/roadmap-0.0.11-mario/session-close-moving-average-strategy-check.log`.
After Mario added only lifecycle metadata and documentation to that same
strategy module, a fresh explicit-file check again succeeded but required
1:52.21 at 354,128 KiB peak RSS with no phase output. The repeated result on
compiler HEAD `245944b12` confirms that the latency is stable frontend/closure
cost rather than a one-off failing path. Evidence is retained at
`target/roadmap-0.0.11-mario/session-close-moving-average-metadata-check.log`.

- [ ] Emit live phase progress and final timings for dependency discovery,
  interface loading, type checking, monomorphization, native planning,
  lowering, C/C++ compilation, linking, test discovery, instrumentation, and
  execution.
- [x] Report current and process-peak RSS at every enabled frontend,
  type-checking, closure, native-planning, code-generation, linking, and test
  phase boundary and in long-running planning heartbeats.
- [x] Report reachable declarations/providers, generated native units, helper
  reuse, cache hits, and attributed invalidation reasons.
- [ ] Plan native providers from the reachable program closure. Adding an
  unused provider must not change helpers, native units, planning time, or RSS.
- [ ] Reuse unchanged dependency interfaces, native helpers, monomorphized
  closures, and native images across `check`, focused `test`, and package gates.
- [x] Compile focused tests from their transitive import closure rather than the
  complete package graph.
- [ ] Keep ordinary local validation below the 10-minute goal and 15-minute
  hard ceiling. A phase silent for 10 seconds must emit progress.
  **December 14 measurements.** Local admission of `e733e5482` took about
  24 minutes with concurrent builds. All 14 library shards passed. Shard
  2 took 192.73 seconds and spent most of that time in the browser DOM
  fixture. The [frontend comparison](evidence/FRONTEND_TOKENS_2026-12-14.md)
  reduced that test from 145.95 to 118.54 seconds in an isolated harness.
  [Reusing provider summaries within one JavaScript link](evidence/JS_LINK_INTERFACES_2026-12-14.md)
  took 42.70 seconds in the first run. A separate pair under higher load
  took 328.54 seconds before reuse and 145.29 seconds with it. The emitted
  program and assertions matched byte for byte. Peak RSS rose by 5–7 MiB.
  Recheck the slowest shard and the entire hook on the same controlled host.
  The local deadline remains open.
  **December 14 command tests.** On staged tree
  `c86442354de0df3a7cf261f999cce647cf6a6c8e`, the affected `commands::`
  tests alone took 1,546.65 seconds with one test thread and concurrent
  compilation. Of 2,183 tests, 2,177 passed and five were ignored. The
  installer rollback test exhausted the temporary filesystem while
  copying the backup of a 347,901,760-byte test executable. The same
  binary passed the exact test in 1.03 seconds with a separate temporary
  directory. A full retry is required. Account for temporary disk space
  and the cost of the command tests when measuring the complete hook.
  **December 14 syntax change.** Pre-commit passed on `2d206a4f6`
  in about 21 minutes 56 seconds under concurrent compilation, measured
  from hook log creation to the local commit. This exceeded the ceiling
  by nearly seven minutes. The initial compiler build took 88 seconds.
  Preparing the test harness took another 263 seconds. The slowest of
  14 library shards was shard 8 at 103.45 seconds with up to three shards
  running at once. The subsequent workspace suite reused all 14 receipts
  and took 309.78 seconds, including 169.91 seconds in workspace integration.
  Measure harness preparation and integration separately on a controlled
  host before attributing the overrun to the slowest shard.
  The opaque-constructor change `4fd16d513` took 20 minutes 59.84 seconds
  from hook log creation to final write with other local builds running.
  The candidate compiler took 130 seconds. Shard 8 again took longest
  at 114.36 seconds. All 14 receipts were reused in the workspace run,
  which still needed 311.72 seconds, including 171.17 seconds for
  integration. The full hook exceeded the hard ceiling by six minutes.
- [ ] Compile pre-commit compiler binaries, Clippy, and affected Rust tests
  under the single `validation-union` feature graph so Cargo reuses one
  library and test harness instead of rebuilding incompatible feature sets.
  Follow-up audit found that local workspace integration and hosted Terlan
  integration still omitted that feature set. Local commit `917bb144c` aligns
  those two owners while preserving their package/test selections and the
  support-only owner's independent feature graph. All 296 orchestrator unit
  tests and strict library/test Clippy pass. Full admission is pending; matching
  requested compiler features does not by itself prove identical workspace
  dependency fingerprints or the release resource budget. See
  [integration feature reuse](evidence/INTEGRATION_FEATURE_REUSE_2026-12-12.md).
  **December 14 follow-up.** Admission of `47d77a34d` compiled the library
  twice with identical top-level features. Cargo fingerprints differed for
  55 of 77 direct dependencies and the four-tool digest changed during
  integration. [Preparing tools and integration together](evidence/LOCAL_WORKSPACE_INTEGRATION_2026-12-14.md)
  preserved the digest on a stable Rust fixture. The full workspace plans
  have matching compilation units. Verify reuse and time both broad and
  focused admission on the full compiler before closing this gate.
  Another baseline on tree `f665562e5` ran all 14 library shards and
  1,135 integration tests, then spent 98 seconds preparing the workspace
  integration targets. All four tools changed. The toolchain digest moved
  from `66c7eab545f4c7ed619dedf7e804d7104d4235ff11aae9dd2e4498a1fd0b2af7`
  to `2629dbc6095bd2f64c6a28cbf8ff2aefb95bdf90398d18ee9d765f22d3744a73`.
  This tree predates the workspace preparation change. Measurements are in
  `.terlan/grammar-candidate/recovery-1214/syntax-chunks/fmt-digest.*`.
- [ ] Keep a warm focused source check below 5 seconds and 256 MiB peak RSS,
  and a cold focused source check below 15 seconds and 384 MiB peak RSS.
  Report discovered, loaded, reused, and invalidated interfaces plus attributed
  cache misses. Rechecking an unchanged source and dependency closure must not
  parse or reload unchanged interfaces. Mario's source-only
  `terlc check src` in `packages/trading-model-moving-average` passed on
  compiler `245944b12`, but required 2:39.31 at 325,568 KiB peak RSS on
  2026-12-12. This is within the memory ceiling but more than ten times the
  cold latency budget and emitted no phase attribution during the wait.
  Evidence: `target/roadmap-0.0.11-mario/moving-average-source-check.log`.
  An uncontended, unchanged second check of two Polars-free Mario validation
  support files required 2:50.39 at 484,224 KiB peak RSS and still announced
  both inputs as `2 changed file(s)`. The files had already completed the same
  check immediately beforehand. The latency and memory measurements exceed
  the targets. The old progress message counted selected paths before
  examining the cache and cannot establish an invalidation. Evidence is at
  `target/roadmap-0.0.11-mario/boundary-session-fixture-warm-source-check.log`.
  **December 14 recheck.** On frozen Mario inputs, selecting all 15 moving-
  average sources reported 15 changed files even with 64 syntax hits and
  zero misses. The batch took 10.36 seconds cold and 8.56 seconds warm.
  The directory command retains a broader validation scope and took 34.36
  and 11.78 seconds respectively. Dependency source preparation appeared
  in 58% of 4,107 warm CPU samples on a separate debug build.
  [Directory syntax reuse](evidence/DIRECTORY_CHECK_2026-12-14.md) gave
  1,237 hits and zero misses on both warm checks. They took 5.61 and
  5.65 seconds with peak RSS of 272,836 and 273,772 KiB. Each still spent
  about 3.7 seconds rebuilding the interface graph. The cold run took
  63.57 seconds. These unoptimized runs leave the release gate open.
  [Reusing the complete graph](evidence/SOURCE_GRAPH_2026-12-14.md)
  brought both initial warm runs to 3.66 seconds at or below 210,208 KiB,
  with the same dependency hashes for all 15 modules. Cold execution took
  58.17 seconds. All eight additional warm candidate checks exceeded five
  seconds alongside the Rust suite, though each used less peak memory
  than its paired control. Recheck under controlled release conditions.
  Four subsequent warm pairs as the library suite finished had median
  times of 8.76 seconds before reuse and 5.555 seconds after it. Median
  peak RSS fell from 274,604 to 209,706 KiB. These checks kept the full
  1,237-file dependency scope. Logs and CPU measurements are under
  `.terlan/grammar-candidate/recovery-1214/check-graph/later-*`.
  The [release compiler on the graph reuse tree](evidence/RELEASE_CHECK_2026-12-14.md)
  checked the same directory in 11.88 seconds cold at 178,800 KiB and
  1.23 seconds on both warm runs at or below 164,120 KiB. All 1,237
  dependencies hit the syntax cache. Both warm runs still derived the
  interface graph in about 0.7 seconds. Keep the gate open for persistent
  interface reuse, invalidation accounting and a final candidate rerun.
  **Confirmed invalidation failure, 14 December.** On the same release
  tree, a consumer imported `demo.Provider.{answer}` and returned the
  result as `Bool`. After a successful check and unchanged warm check,
  deleting the sole provider in a path dependency yielded exit 0 and
  zero type checks. A clean cache rejected that same input with
  `module_import` and exit 1. Leaving an unrelated source in the dependency
  also produced the expected error. Removing a local sibling provider
  reproduced the warm success and cold rejection. A body-only edit kept
  the dependent valid and a `Bool` to `Int` signature edit correctly failed
  twice. Logs are under `.terlan/grammar-candidate/recovery-1214/` in
  `provider-edits` and `local-edits`.
  Require identical cold and warm rejection after removal, repeated
  rejection until restoration, successful recovery, and preservation of
  interfaces owned by other roots before closing this finding.
  The [provider-removal candidate](evidence/PROVIDER_REMOVAL_2026-12-14.md)
  rejected both deletions twice, matched cold rejection, and recovered
  after restoration. All 36 focused compiler tests, six incremental
  and source-root tests, and eight isolated storage tests passed.
  Repeat with the final staged compiler and retain the independent
  requirement for persistent interface reuse.
  On December 14 [compiler shard 9](https://github.com/terlan-lang/terlan/actions/runs/49341261472/job/151844368745)
  failed on `9d42b13f4` while publishing `demo.Main`. The cache reported
  `database is locked`. A four-writer storage regression reproduced the
  same failure in 0.04 s. A deferred transaction read directory ownership
  before trying to reserve the writer. Reserving the writer at transaction
  start kept the ownership lookup and publication atomic under contention.
  With the original five-second timeout all 40 storage tests passed.
  Forty more runs of the concurrent regression each checked that four
  independent roots retained their latest manifests and retired only their
  own interfaces. On staged tree `9e460b699e3b31f4a83de5f93e33e18bdc7a6804`
  the compiler built the original multi-root fixture in three groups of
  four processes using one shared cache and independent output paths.
  All 12 produced `vm/demo_Main.tvm` without a separate `demo_Util.tvm`.
  The single database retained both module interfaces and passed SQLite
  integrity checking. Recheck the original test on hosted compiler CI.
  **SPY integration gate (December 14):** the original selector candidate
  `50ba0a297` still uses a deferred transaction in `publish_batch`.
  Its release trio passed all 20 reduced selector variants, then one
  `make spy-selection-run` failed during the 14.54 s incremental build:
  `cannot publish cached interface trading.risk.ExecutionOrderAdmission:
  database is locked`. Not a regression on `9e460b699`: that storage
  change is absent here. Verify both sets of fixes on one tree. See Mario
  `target/goal-continuation-2026-12-14/spy-QtYF7l/selection-run.log`
  and `cert/sha256` (compiler `e801372a`, VM `9fc39553`, worker `f9f679b6`).
  A second isolated project with the paired selector passed source
  checking but hit the same lock on `trading.strategy.fitness.FitnessFeedbackPolicy`
  after 28.81 s of building (`paired-spy-selection-run.log`). In the
  selector tree the storage package differs from upstream `1374d5fe7`
  only in `interface_cache.rs` and its regression test. Retest with
  that unmodified package alongside the specialization fixes.
  **December 14 integrated result.** An isolated release build of
  `50ba0a297` with `crates/terlan-storage` from `1374d5fe7` passed all
  20 reduced selector variants. On the same paired project that hit
  the second lock, `make spy-selection-run` built the optimized runner
  in 258.83 s (5,072,820 KiB peak RSS) and entered historical execution.
  Compiler `fae0393f`, VM `9fc39553`, worker `f9f679b6`. Evidence in
  `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/` under Mario:
  `sha256`, `adaptive-*.log`, `paired-spy-selection-run.log`. This
  verifies the combined candidate, not the final release distribution.
  The selected BacktestReport check took 4.78 seconds cold and 2.69 seconds
  warm, with 220 hits and one miss. The missing artifact was the selected
  source itself. Its serialized syntax reached 258 nested containers and
  the default JSON decoder rejected it at column 201,498. Preserve depth,
  size and exact round-trip checks when addressing this miss. The timing
  compiler SHA-256 was `8ed07b51eea2f84e9bbcc5e5c8f68c23483e6d4212fd169de84903c298b2ebee`.
  Logs and input hashes are in `.terlan/grammar-candidate/recovery-1214/check-1214/`.
  [Segmented syntax storage](evidence/SYNTAX_SEGMENTS_2026-12-14.md)
  reduced the private cache record to 75 nested containers. A fresh CLI
  process reused all 221 inputs and reproduced both phase manifests
  exactly. The unoptimized report check took 7.08 seconds cold and 2.92
  seconds warm. The warm trace still shows a second 189 ms parse of the
  selected file in the formal pipeline. Reuse that same prepared syntax
  while preserving native policy checks, diagnostics and phase output.
  On source tree `8049cba9ce6a167b1867e59ef81cb631dc001a22`, prepared
  syntax passed 82 focused tests. BacktestReport reused all 221 inputs
  and spent 1 ms copying prepared syntax. A selected 15-file batch
  reused 64 reachable inputs, repeated native policy and type checks
  for all 15 files, and produced identical phase manifests without a
  second parse. An invalid edit missed the cache and failed type checking.
  Restoring the source recovered a hit. Pure policy rejected a native
  declaration. Across four alternating warm pairs each compiler won twice
  under concurrent builds. Median peak RSS was 236,938 KiB before reuse
  and 232,244 KiB after reuse. These unoptimized timings cannot establish
  a repeatable speedup. Logs are in
  `.terlan/grammar-candidate/recovery-1214/prepared-syntax/`.
  [Sharing imported aliases within each phase](evidence/IMPORTED_ALIASES_2026-12-14.md)
  reduced the median warm selected-file check from 11.705 to 5.68 seconds
  across four alternating pairs on the same 15 files. All manifests
  matched. The focused suite passed 1,155 tests and the separately
  invoked release collection sweep passed. Recheck release performance
  with the optimized compiler.
  A controlled eleven-file Mario communication slice now nearly meets this
  boundary: source checking reports 5.30 seconds, while documentation lint plus
  checking completes in 6.02 seconds at 255,528 KiB process peak RSS on frozen
  compiler artifact `99395be7...`. Preserve this semantically passing typed
  message graph while bringing the source phase below the five-second target and
  reporting cache reuse. Evidence:
  `target/roadmap-0.0.11-mario/core-communication-documentation-check.log` and
  `target/roadmap-0.0.11-mario/core-communication-documentation-check.time`.
  A six-file Mario clearing slice meets this boundary on the same frozen
  toolchain: source checking reports **3.90 seconds**, while documentation lint
  plus checking completes in **4.47 seconds** at **254,828 KiB process peak
  RSS**. Preserve this passing 30-declaration FSM and assurance graph as a
  positive focused-check control while adding explicit cache-reuse attribution.
  Evidence is retained at
  `target/roadmap-0.0.11-mario/core-clearing-documentation-check.log` and
  `target/roadmap-0.0.11-mario/core-clearing-documentation-check.time`.
  The [release compiler rerun](evidence/RELEASE_BUDGET_2026-12-14.md)
  passed both TL0006 and source checks. Communication took 5.75 s cold
  and 4.13 s warm with 15 of 15 reachable syntax hits. Clearing took
  6.08 s cold and 2.65 s warm with 153 of 153 hits. The matching debug
  and release executables passed the size gate on tree `684c9a942`.
  Both split builds exceeded 900 s with one job and concurrent validation.
  The one-file universal validation contract is a smaller positive control:
  lint plus checking completes in **4.28 seconds** at **164,932 KiB peak RSS**
  on the same immutable toolchain. Evidence is retained at
  `target/roadmap-0.0.11-mario/core-validation-documentation-check.log` and
  `target/roadmap-0.0.11-mario/core-validation-documentation-check.time`.
  A three-file causal market-feature slice also meets the target: source
  checking reports **4.41 seconds**, while lint plus checking completes in
  **4.78 seconds** at **200,648 KiB peak RSS**. Evidence is retained at
  `target/roadmap-0.0.11-mario/core-features-documentation-check.log` and
  `target/roadmap-0.0.11-mario/core-features-documentation-check.time`.
- [ ] Make an explicit single-file `terlc check path/to/File.terl` load and
  analyze only that file's transitive import closure. Add a regression with a
  small tagged failure union and prove cold and warm execution satisfy the
  focused source-check budgets, report closure/cache counts, and emit phase
  progress rather than spending nearly two minutes silently in frontend work.
  Minimal confirmation on candidate `117c85ee`: a selected constant-returning
  function passes alone in 3.077s, but the same source fails when an unimported
  sibling contains invalid syntax; it also fails when an unused declared path
  dependency contains invalid syntax. The selected file imports neither.
  Fixtures, compiler SHA-256, exit statuses and logs are retained at
  `target/compiler-push-2026-12-12/focused-check-unreachable-baseline/results.json`.
  `commands/check/project.rs::run_selected` eagerly parses all own roots and
  calls `dependencies::source_interfaces` before filtering selected inputs.
  Focused test preparation already uses `SourceModuleIndex::transitive_closure`;
  validate reuse of that path-selection mechanism for checking, including
  transitive imports, receiver providers and imported trait contracts. These
  small fixtures establish incorrect selection, not the application timing gate.
  Local commit `fecfaebe` now uses that index for selected-file interface
  preparation. All 13 `commands::check` tests pass, including the transitive
  dependency/unused-source regression and existing script, batch and directory
  checks; strict compiler-library Clippy passes. Final candidate admission and
  application cold/warm timing remain pending. A broader test-target Clippy
  invocation found 110 errors in 65 unchanged source files; it is recorded as
  failing, with no lint suppression. See
  [selected check closure evidence](evidence/SELECTED_CHECK_CLOSURE_2026-12-12.md).
  Candidate CLI follow-up passes all three original reproduction cases.
  Mario's current `SessionMarketObservationFailure.terl` now checks in 3.11s
  cold at 163,024 KiB peak RSS and 3.08s warm at 161,872 KiB, using a fresh
  task-owned cache and unchanged source/compiler identities. These observations
  ran alongside full admission; they do not certify every application workload,
  persistent interface reuse or the final release performance gate. Exact logs,
  hashes and `/usr/bin/time -v` output: `selected-source-mario-check.json` and
  `selected-source-mario-{cold,warm}.{log,time}` under the same evidence root.
  The larger current `BacktestReport.terl` passes in 7.85s cold at 223,120 KiB
  and 7.82s warm at 222,012 KiB; the warm latency requirement remains unmet.
  A successful diagnostic trace records 400 source opens across 220 paths and
  no `.typi` opens, while the task-owned cache remains empty. Selected-file
  checking does not publish a reusable interface snapshot. Validate persistent
  reuse with transitive-source, import, provider/root and compiler/schema
  invalidation tests before closing the reuse gate. Evidence and limits are in
  the selected-check closure report linked above.
  Local commits `3e3fcc9a` and `0a5212cb` add bounded persistent syntax reuse in
  the separate source-cache crate and wire selected-file preparation to it.
  All 15 cache tests and strict all-target Clippy pass, including corruption,
  source/context/revision invalidation, bounded eviction and payload/key binding.
  Subsequent selected-check and interface integration tests pass; standard
  source reuse is included in candidate `bbfd6893a`, whose full admission remains
  pending. This caches syntax rather than persistent interface snapshots. See
  [persistent source reuse](evidence/PERSISTENT_SOURCE_REUSE_2026-12-12.md) and
  [standard source reuse measurements](evidence/STANDARD_SOURCE_REUSE_2026-12-12.md).
  On frozen inputs, standard syntax reuse changed warm check time from 7.514s
  to 5.626s and cold check time from 8.199s to 9.736s; that observation missed
  the five-second target and the cold regression must remain visible.
  Commit `47eee3e40` indexes cache recency lookups without changing transaction
  or eviction policy. All 16 source-cache tests and strict Clippy pass. A copied
  cache microbenchmark reduced 300 recency updates from about 0.926s to 0.319s
  with 24 KiB of index overhead; see
  [recency index evidence](evidence/SOURCE_CACHE_RECENCY_INDEX_2026-12-12.md).
  Candidate `0497b1395` subsequently passed the same 5,489 frozen inputs in
  9.494s cold and 3.691s, 3.719s and 3.681s warm. Input and compiler hashes
  remained unchanged. These observations meet the warm timing target locally,
  but overlapped full admission and do not establish controlled-host release
  certification or isolate the index's contribution. Full candidate admission
  remains pending; see
  [frozen source-check measurements](evidence/FROZEN_SOURCE_CHECK_2026-12-12.md).
  Fresh evidence from the Polars-independent generic
  `BoundarySessionBacktestRunner.terl` succeeds but requires 2:16.44 at
  423,056 KiB peak RSS with no output before the final timing record. The run
  used compiler artifact
  `08def7a7e03e0edcdd14f7e6af25f7fa9b0d9a51732007e98697dc8b99b11fdc`
  from source revision `245944b12`; evidence is retained at
  `target/roadmap-0.0.11-mario/boundary-session-runner-source-check.log`.
  Mario then split the pinned SPY result-acceptance contract into a source file
  whose transitive imports contain no Polars source adapter. An explicit check
  of that file nevertheless parses the package's declared but unreachable
  `terlan-polars` dependency and fails on `DataFrame.terl` before checking the
  selected file. Compiler artifact
  `356fb598aebe7b08d8c26fea0170434bd5d463122eb246ca27835f6c0b697bce`
  required 2:43.57 at 185,288 KiB peak RSS under concurrent build load before
  exposing the wrong closure. This is semantic closure evidence in addition to
  the latency evidence: an explicit-file check must not parse unreachable
  package dependencies. Evidence is retained at
  `target/roadmap-0.0.11-mario/pinned-spy-acceptance-check.log`.
  After Polars migrated the removed syntax, the same Mario acceptance source
  checks successfully and its composed rejection-vocabulary/source gate passes
  in **7.68 seconds** at **213,700 KiB peak RSS** on debug artifact
  `dcbf241b5d2d9f821d221fc72338414c163304387328c99500e59859f1bed88d`.
  This removes the package grammar as an application blocker but does not prove
  that explicit-file closure selection stopped parsing unreachable providers;
  retain the domain-neutral negative closure regression. Evidence is retained
  at
  `mario/target/goal-continuation-2026-12-12/full-spy-session-close-acceptance-current.{log,time}`.
  A later explicit check of Mario's 425-line `BacktestReport.terl` succeeded on
  unchanged compiler HEAD `245944b12` and debug artifact
  `5de37fd9a2f439b7e89f418de1e408e60340ed4f66302fcc6f70159ea90ef112`,
  but still required 3:23.83 at 411,380 KiB peak RSS while emitting no phase or
  closure attribution. The selected file has no native execution request; this
  independently exceeds both focused-check latency and memory budgets.
  Evidence is retained at
  `target/roadmap-0.0.11-mario/backtest-report-source-check.log`.
- [ ] Make whole-workspace lint incremental, attributed, and bounded. Mario's
  `api-docs-audit` linted the complete application workspace for missing public
  documentation and required 15:18.12 at 95,712 KiB peak RSS before reporting
  4,949 actionable `TL0006` diagnostics. It emitted no phase or file-progress
  attribution during the CPU-bound run and crossed the ordinary 10-minute goal
  as well as the 15-minute hard ceiling. This measurement overlapped an
  adjacent compiler rebuild and therefore is diagnostic evidence rather than a
  controlled release benchmark, but the command itself remained at 95% CPU and
  must not be the only way to validate documentation changes. Add changed-file
  and dependency-aware linting, cache unchanged declarations, print periodic
  progress and remaining-work counts, and preserve a separate explicit full
  audit. Evidence is retained at
  `target/roadmap-0.0.11-mario/mario-api-docs-audit-full-workspace.log`.
  A controlled explicit-file gate over Mario's complete backtest domain now
  provides a smaller current baseline: lint plus source checking all 85 modules
  and 694 documented declarations passes in 58.61 seconds at 1,478,620 KiB
  process peak RSS on compiler artifact `99395be7...`; the source-check phase
  itself reports 39.23 seconds. This is semantically correct and below the broad
  time ceiling, but its roughly 1.4 GiB working set remains disproportionate for
  documentation admission. Preserve the passing graph while attributing loaded
  versus reused interfaces and reducing memory. Evidence:
  `target/roadmap-0.0.11-mario/backtest-documentation-check.log`,
  `target/roadmap-0.0.11-mario/backtest-documentation-check.time`, and
  `target/roadmap-0.0.11-mario/backtest-documentation-declaration-audit.txt`.
- [ ] Attribute the long silent phase before native tests start on the
  session-replay graph (Mario, 2026-12-13, debug compiler SHA-256 prefix
  `9def3f31`). From `validation/boundary-session-moving-average`, run
  `terlc test tests/validation_boundary_session/BoundaryMinuteExecutionCadenceTest.terl`.
  With no coverage requested it had consumed 14:01 CPU after 11:30 elapsed,
  RSS 2,524,704 KiB, without a test-start message. In separate clean roots
  SessionMemberReplayTest and SessionSwarmRunnerTest with targeted coverage
  both exceeded 16 minutes before any test-start line. These are lower bounds
  during concurrent work, **not** a hang diagnosis or a release benchmark.
  Separate interface loading, specialization, native emission, linking and
  actual test runtime; provide progress and compare cold/warm isolated runs.
  Process sample and logs: Mario
  `target/goal-continuation-2026-12-13/spy-recovery-SUbfZ5/{compiler-latency-sample.txt,replay2.log,adaptive-oJ4ZTF/session-member-replay-test.log,adaptive-T7186k/session-swarm-runner-test.log}`.
  Follow-up: the minute-cadence test eventually passed. The two member
  replay tests passed (5/5 declarations) after **1,727.34 s** at **4,369,164
  KiB** peak RSS. In the same workspace the next four SessionStrategyBarTest
  cases passed (14/14) in **20.65 s**, 378,268 KiB. These are different
  workloads, not a controlled cache comparison. Neither time measures
  historical SPY execution. See `adaptive-oJ4ZTF/session-strategy-bar-test.log`.
  The first paired swarm integration ran successfully in 1,998.43 s
  (4,585,636 KiB peak RSS). Separately, on the three-file selection-v3
  application, `terlc check src` passed in 193.50 s at 517,392 KiB;
  subsequent `terlc check src/trading_session_selection_runner/Main.terl`
  passed in 89.05 s at 309,000 KiB. Same snapshot, debug compiler and
  priority, concurrent load and possible cache reuse, not a controlled
  speedup. Attribute repeated dependency work across the three roots
  before changing gate scope. See Mario's same evidence directory,
  `adaptive-iGDE2O/{roots.list,v3check,v3main}`.
  With paired scoring added, the isolated integration gate passed 1 test
  (7/7 declarations) in 2,233.40 s at 4,671,860 KiB peak RSS. This is
  end-to-end test time under concurrent load, not isolated VM execution
  time. See `adaptive-luppyd/paired.log` under the same evidence root.
  December 15: on the receiver-migrated Mario snapshot and development
  compiler SHA-256 prefix `dd9ea05f9660fbd6be`, the five-session Polars
  fixture with standalone NAV capture passed (1 test, 45/45 declarations).
  `make identified-session-selection-test` took 654.21 s wall, 2,028.95 s
  user CPU and 5,601,692 KiB peak RSS. At 620 s there was still no test
  start in the redirected log. This is end-to-end under concurrent load,
  not a phase breakdown, VM benchmark or regression claim. Mario evidence:
  `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/shadow-history-a5df.log`.
  Same compiler, expanded Polars fixture with two disjoint synthetic test
  weeks and an overlap rejection: passed 50/50 declarations, 743.56 s
  wall and 5,597,768 KiB peak RSS. This changes the workload, not an
  isolated before/after latency comparison. See `paired-history-m6mU.log`
  in the same Mario evidence directory.
  The same debug compiler successfully built the full-equity SPY
  executable with `build --incremental applications/trading-session-backtest-runner --target terlan-vm --release`
  in 28:43.12 (4,673,640 KiB peak RSS, concurrent load). This is the
  optimized application build only, excluding prerequisite checks and
  execution. See `replay2.log` and `verified.attempts/run.IeHKm7Pp/runner.build`
  for the frozen input digests and runner SHA prefix `67f0df6d`.
- [ ] **Separate VM profile from application optimization in historical
  replay diagnostics (Mario, 2026-12-13).** A release-mode application
  with the development debug VM `eef62283` reached a sampled Polars
  snapshot position of 17,129,472 bytes after 1,103 s wall, 1,089 s VM
  CPU, 294,020 KiB VM peak RSS. The prior release VM experiment sampled
  that position at 119 s wall, 108.94 s VM CPU, 286,744 KiB VM peak RSS.
  Input read-ahead only, not bars traded or an ETA. Different compiler,
  runtime and workload versions, different concurrent load, 30 s sampling;
  **not** an isolated regression or grounds to blame the CSV reader.
  Compare matched debug and release builds of one revision, measure
  ingestion and execution separately and report the executing VM profile.
  See Mario `target/goal-continuation-2026-12-13/`:
  `spy-recovery-SUbfZ5/replay2-progress.csv` and
  `runtime-optimization/configured-heap/extended-progress.csv`.
  Follow-up on **the same full-equity payload** (SHA-256 prefix
  `bf998891`, extracted from runner `67f0df6d`): release VM `b00f417e`
  with borrowed list views completed in 21:21.60 (1,421,980 KiB peak,
  256 MiB hard heap). Economics and input checks passed; this still
  misses 900 s. Direct diagnostic only, not packaged verification.
  See `spy-recovery-SUbfZ5/release-diagnostic-H3DvX7/` for hashes,
  image, output, resource and progress records. This changes VM revision
  and build profile together, not an isolated optimization measurement.
- [ ] Preserve the concrete generic Result payload of a trait receiver
  called with literal `Unit` across a grouped `when` (2026-12-13). This
  fails even in one module, without imports from Mario or multiple traits.
  From `mario/target/goal-continuation-2026-12-13/equity-IgBDcp`, run
  `terlc check src/probe/ProjectionTest.terl` (passes) then
  `terlc test src/probe/ProjectionTest.terl` (native failure on release
  86c0b7685 and debug f0e82b0c). In the second binding below:

  ```terlan
  Ok(opening) <- node.open(7, Unit);
  Ok(next) <- node.prepare(opening.current_state())
  ```

  `Opening[Node, Int, Unit, Int].open` returns `Result[Step[Int], Int]`.
  Instead of specializing `Step[S].current_state` at Int, native lowering
  reports `native_ir.generic_argument` for `Var(opening)` against
  `Apply(probe.ProjectionTest.Step;Named(S))`. Controls pass natively on
  86c0b7685: keep the trait but use Int setup (`equity-RZBv7D`), remove
  setup (`equity-NFeIai`), or retain Unit but make open an ordinary
  receiver (`equity-ihDM2Y`). Require all four to return 7; reject a
  mismatched projected type. Recheck Mario's `make session-strategy-bar-test`
  (`equity-Qe69Nw/test.log`), where the projection is from
  `SessionOpeningFsm.open_session` into `prepare_close`. This blocks
  selector parity, not the standalone SPY moving-average replay.
  Rechecked all three independent adaptive regressions using debug SHA
  `55c68aac` at 16:17 EET on 2026-12-13. ProjectionTest still fails
  during native specialization (1), Dispatch rejects Some at check (1),
  and Siblings overflows the command thread (134). Individual diagnostics
  and binary digest: `mario/target/goal-continuation-2026-12-13/equity-yTVaFI/`.
  **Development recheck, 2026-12-13 19:27 EET:** compiler SHA-256 prefix
  `9def3f31` passes the native ProjectionTest and checks both Dispatch
  probes (Some and None, migrated to square-bracket bounds) and Siblings.
  SessionEqualWeight, SessionSwarmReplay, SessionSwarmRunner,
  SessionMemberReplay and SessionSwarm all pass direct source checks.
  This is not yet a native population or release-candidate result.
  Evidence under `mario/target/goal-continuation-2026-12-13/spy-recovery-SUbfZ5/`:
  `probes/checks`, `adaptive-EUUBEZ/checks`, and `toolchain/toolchain.sha256`.
- [ ] Resolve generic receiver trait bounds for directly constructed Option
  arguments. With release 86c0b7685 and the local debug terlc, this fails
  with "no receiver method forward / 2 for Router; candidates: Router":

  ```terlan
  module probe.Dispatch.
  import std.core.Option.{Some, Option}.
  pub struct Router {}.
  pub trait Route[R, Input] {
      (receiver: R) route(value: Input): Int.
  }.
  pub impl Route[Router, Option[Int]] for Router {
      (receiver: Router) route(value: Option[Int]): Int -> 1.
  }.
  pub (receiver: Router) forward[R: Route[R, Input], Input](destination: R, value: Input): Int ->
      destination.route(value).
  pub run(router: Router): Int -> router.forward(router, Some(1)).
  ```

  From Mario's target/goal-continuation-2026-12-13/equity-uzlw7Q run
  `terlc check src/probe/Dispatch.terl`; the control in equity-onAGwN
  returns the exact same Some(1) from a declared Option[Int] function
  and passes. Require native execution for both and reject Some("wrong").
  Mario's SessionTargetStrategyTest has the same discrepancy at all three
  execute_next_session calls (Option[ControlTarget]); the typed control
  source-checks without changing the runner, imports, or trait impl.
  The direct None argument fails as well with the unique Route instance
  (`equity-kfPhId/src/probe/Dispatch.terl`). Require inference only if
  unambiguous. Recheck `make session-member-replay-test` (execute_session
  with None) and `terlc check src/trading/backtest/adaptive/SessionMemberReplay.terl`
  from Mario's trading-backtest package (execute_next_session with Some).
  Also check the new consumer and both providers independently:
  `SessionSwarmRunnerTest.terl` passes source checking while
  `SessionSwarmRunner.terl` still rejects both the None opening and Some
  continuation. `TrendReversionPopulation.terl` rejects the None opening.
  Logs: `equity-8RqzCi/` with release 86c0b7685. Require native
  `make session-swarm-runner-test` after the independent SessionSwarm
  const-generic crash is resolved; a consumer-only check is insufficient.
  Local debug binary f0e82b0c still rejects the Some case; it also aborts
  on the sibling-applications probe below. Logs: `equity-FJTOwE/`.
- [ ] Terminate const-generic type rewriting on sibling applications inside
  a product. From Mario, `cd packages/trading-backtest` then
  `terlc check src/trading/backtest/adaptive/SessionSwarm.terl` aborts
  (134, `terlc-check-0`) on release `86c0b7685` and debug binary SHA prefix
  `09ea12c9`. Both AdaptivePopulationControl and SessionSwarmFailure check
  separately. GDB shows repeated `rewrite_const_generic_type_text` frames.
  At `crates/terlan/src/compiler/value_lifecycle/const_generics.rs:477`
  a second bracketed application causes recursion on the entire rebuilt
  string, reprocessing the same first application without advancing.
  Minimal independent reproduction (keep the constant to exercise lifecycle):

  ```terlan
  module probe.Siblings.
  import std.collections.List.{List}.
  import std.core.Result.{Ok, Result}.
  pub const LIMIT: Int = 1.
  pub pair(): Result[{List[Int], List[Int]}, Int] -> Ok({[], []}).
  ```

  In Mario's `target/goal-continuation-2026-12-13/member-fitness-N0NzkB`,
  `terlc check src/probe/Siblings.terl` aborts in `terlc-command`, while
  `src/probe/Single.terl` (second member Int) passes. Both passed without
  LIMIT. See sibling directory `member-fitness-FXJX0k/stack.log`.
  Require both siblings to be processed, including a real constant expression
  in the second position, and retest the original session selector. Raising
  the stack or skipping later types does not address this defect.
  The native path also aborts: Mario `make session-swarm-test` with that
  release compiler exits through `terlan-frontend-2` (134), before the
  ranking-reversal test executes. See `member-fitness-Cc0ln4/test.log`.
  **Validation on 2026-12-13.** Staged compiler SHA-256 prefix
  `7b997ae4` passes both Single and Siblings. The original compiler aborted
  with 134 on Siblings. The new lifecycle test checks the actual nested
  product after substituting LIMIT and double(LIMIT) as 1 and 2. All 12
  focused tests passed. SessionSwarm source checking passed in 1m24.31s
  at 285,212 KiB peak RSS. The native ranking-reversal test passed in
  8m29.94s at 856,456 KiB with 4/4 declarations covered. Repeat on the
  release candidate. Evidence in Mario under
  `target/goal-continuation-2026-12-13/runtime-optimization/adaptive-7b997ae4/`.
- [ ] Eliminate the source-check stack overflow on Mario's current trading-core
  graph. Add a domain-neutral regression that preserves the triggering import,
  generic-bound, and provider-closure shape; prove checking completes with
  bounded recursion and within the focused source-check time and memory
  budgets. A stack increase is not an accepted fix, and failure must report an
  attributed compiler phase rather than aborting the process.
- [ ] Eliminate the focused native frontend stack overflow on Mario's moving-
  average package graph. On compiler `245944b12`, after Mario removed every
  obsolete `let` declaration from `when` binding groups, the exact command
  `terlc test tests --coverage --coverage-threshold 100` in
  `packages/trading-model-moving-average` aborted in `terlan-frontend-4` after
  2:09.40 at 571,580 KiB peak RSS. Preserve the package's complete test and
  100% declaration-coverage contract, isolate the triggering closure in a
  domain-neutral native regression, and return an attributed bounded failure
  rather than overflowing. Increasing worker stack size is not an accepted
  fix. Evidence is retained at
  `target/roadmap-0.0.11-mario/moving-average-native-stack-overflow.log`.
- [ ] Keep a focused native regression below 30 seconds and 1 GiB peak RSS, and
  a broad release-candidate compiler gate below 5 minutes and 4 GiB peak RSS.
  Mario's two-file session-stream regression (10 tests plus 100% declaration
  coverage across six source files) passed on compiler `245944b12`, but took
  44.10 seconds at 534,212 KiB peak RSS on 2026-12-12. Preserve the passing
  result while bringing focused native planning/execution under this budget.
  A later one-test Mario construction proof covering only three source
  declarations also passed, but required 162.20 seconds at 530,736 KiB peak
  RSS with development compiler artifact
  `356fb598aebe7b08d8c26fea0170434bd5d463122eb246ca27835f6c0b697bce`.
  This confirms that native planning latency remains largely independent of
  test and declaration cardinality. Evidence:
  `target/roadmap-0.0.11-mario/boundary-session-execution-fixture.log`.
  A later focused Mario accounting regression selected exactly one test and
  disabled coverage instrumentation. It passed, but still required 4:21.52 at
  2,274,816 KiB peak RSS on unchanged compiler generation
  `0edb3617a82810df9df1e6af7e8ffdc435d5ce3c1607ed3924348d08405782d7`.
  This exceeds the focused latency budget by more than eight times and the
  memory budget by more than two times before any broad coverage gate is
  requested. Evidence is retained at
  `target/roadmap-0.0.11-mario/backtest-fill-fee-semantic-test-stable-toolchain.log`.
  On 2026-12-13, the development compiler with SHA-256 prefix `32d154cc`
  reached **3,470,052 KiB** process high-water RSS after 2:47 elapsed
  for one selected Mario simulation test without coverage, before producing
  a result. This is a lower bound, not a final timing. From Mario's
  `packages/trading-core`, run `terlc test tests/trading/simulation/SimulationEngineTest.terl --name same_side_orders_share_one_participation_budget_in_submission_order`.
  The test uses three orders and two observations, not historical data.
  The original measurement predates the shared-liquidity correction; compare
  the corrected two-file `make core-simulation` gate too. Mario evidence:
  `target/goal-continuation-2026-12-13/latest-compiler-32d154cc/budget-native-1633823.log`.
  The corrected native two-file gate passed 23 tests and covered all 60
  selected declarations in **6:36.09 at 4,575,044 KiB peak RSS** on that
  compiler. Both exceed even the broad gate targets. These timings include
  concurrent compiler activity, not an isolated throughput benchmark.
  See `budget-native.time` and `budget-native.log` in the same directory.
  The single-file `make backtest-runner-test` on the same trio took
  **8:10.96 at 4,444,576 KiB peak RSS** (20 passed, 48/48 declarations).
  Inputs are small synthetic events; no SPY CSV or Polars plugin is needed.
  See `queue-native.time` and `queue-native.log` alongside the budget logs.
  The 10:22 debug compiler `3ffa01ab` took 8:23.95 and 4,387,612 KiB
  for the same target after adding two drawdown-halt scenarios (22 passed,
  51/51 declarations). The separate risk gate took 1:54.00 at 685,944 KiB
  for 30 tests. Evidence: `halt-native.{log,time}` and `halt-risk.{log,time}`
  in `mario/target/goal-continuation-2026-12-13/latest-compiler-3ffa01ab/`.
  Filtering the runner to a single three-event accounting test on that
  same compiler after adding a stale-checkpoint rejection took **9:12.33
  at 4,120,360 KiB peak RSS** (1 passed). From Mario's
  `packages/trading-backtest`, run `terlc test tests/trading/backtest/BacktestRunnerTest.terl --name orders_execute_only_on_later_events_and_report_exact_accounting`.
  See `episode-runner.log` in the same directory. Parallel work was
  active; this measures developer wait time, not isolated compiler throughput.
  The complete focused backtest-runner file then passed all 16 tests with
  39/39 selected declarations covered, but required 4:13.66 at 2,747,388 KiB
  peak RSS. Coverage breadth did not materially increase latency over the
  one-test run, while memory rose further above the focused budget. Evidence is
  retained at
  `target/roadmap-0.0.11-mario/backtest-runner-coverage-after-fee-regression.log`.
  A source-only check of one modified Mario benchmark module on compiler
  artifact `88362aea52171c2ff070314eba600660cb15ed88e705f15a791c040ba79cf586`
  also passed, but required 3:05.60 of wall time at 493,992 KiB peak RSS.
  This confirms that the latency floor also affects focused semantic checking,
  before native lowering, test execution, or coverage. Evidence is retained at
  `target/roadmap-0.0.11-mario/buy-and-hold-instrument-bound-source-check.log`
  with the exact generation in the adjacent `.identity` file.
  The first multiplier-aware operational-runner regression selected exactly one
  test and requested no coverage instrumentation, yet required **9:13.35** at
  **4,665,148 KiB peak RSS** before its single assertion set executed and
  passed. It used Mario's stock-type portfolio, planning, risk, trade-statistics,
  report, and benchmark closure on compiler artifact `b976f9e2...` from source
  revision `245944b1285c`. This exceeds the focused native budget by more than
  eighteen times in latency and more than four times in memory, despite one
  selected test. The selected test source gained one additional projection
  assertion after source loading, so this is diagnostic resource evidence, not
  immutable release admission. Exact command output, timing, and toolchain
  identity are retained under
  `mario/target/contract-aware-basket/stock-type-runner-native.{log,time,identity}`.
  The immutable follow-up passed all **17 tests** and **42/42 declarations
  (100%)** under the synchronized release toolchain. The complete command took
  **7:22.70** at **7,349,008 KiB peak RSS**, including a reported **2:07**
  release build; the focused test phase therefore consumed approximately
  5:16 even after paying for an optimized compiler. Release compiler, VM, and
  worker SHA-256 identities, final test-source identity, exact output, and
  timing are retained under
  `mario/target/contract-aware-basket/stock-type-runner-coverage.*`. This is a
  passing semantic gate and a failing resource gate; test count and coverage
  breadth do not justify either the planning latency or 7-GiB command peak.
  The latest owner-correct backtest-runner gate independently passes all **17
  tests** with **44/44 declarations covered (100%)**, proving that converting
  replay-state readiness from a module function to its owning receiver
  preserved native semantics. The focused command nevertheless required
  **9:17.77** at **5,484,320 KiB process peak RSS** on compiler artifact
  `abca8b14ffac01354a6094a299b99dae862a6b0b3ffc60cbfc561683c144c2bc`
  from source HEAD `245944b1285c`; the exact trading-backtest source digest was
  `bdd0c3fa7bc0e5d9f91780d535618c1d405290efa12df85b9f8f0bb036104868`.
  A separate compiler build contended for the shared host during part of this
  run, so wall time is diagnostic rather than an isolated release benchmark.
  The measured process RSS still exceeds the focused budget by more than five
  times, and the command emitted no phase progress before its terminal test
  report. Evidence is retained at
  `mario/target/goal-continuation-2026-12-12/receiver-migration/backtest-runner-test-stable.{log,time}`.
  A smaller typed-communication gate now provides a controlled lower-bound
  measurement on the immutable compiler, VM, and worker generation
  `99395be7...`: **13 tests** pass with **25/25 selected declarations covered
  (100%)** in **48.44 seconds** at **544,748 KiB process peak RSS**. The graph
  contains eleven communication modules covering typed handler dispatch,
  operational agent and message identities, achieved-position facts, and
  causally checked transport envelopes. It is semantically correct and below
  the memory ceiling, but still misses the focused native latency target by
  18.44 seconds. Preserve the exact passing graph while attributing planning,
  lowering, linking, and execution time. Evidence is retained at
  `target/roadmap-0.0.11-mario/core-communication-test.log` and
  `target/roadmap-0.0.11-mario/core-communication-test.time`.
  Mario's independent central-clearing FSM gate provides a second compact
  domain baseline on the same immutable `99395be7...` toolchain: all **4
  tests** pass with **22/22 selected declarations covered (100%)**, but the
  command requires **1:04.32** at **1,181,856 KiB process peak RSS**. The
  fixture executes both terminal Figure 1-3 outcomes, invalid report ordering,
  duplicate and post-terminal rejection, and exact bilateral versus centrally
  cleared execution assurance. It therefore exceeds both the 30-second latency
  target and 1-GiB memory ceiling despite selecting one test module and six
  clearing source modules for coverage. An adjacent compiler build overlapped
  this run, so elapsed time is diagnostic rather than controlled; the measured
  process peak independently remains above budget. Evidence is retained at
  `target/roadmap-0.0.11-mario/core-clearing-test.log` and
  `target/roadmap-0.0.11-mario/core-clearing-test.time`.
  The matching nested generic validation control executes successfully in
  **1.38 seconds** at **134,140 KiB peak RSS** on that exact toolchain. This
  establishes that receiver-based `Validate` specialization itself remains
  within budget; the clearing and communication costs arise from their broader
  executable closures rather than the universal validation trait alone.
  Evidence is retained at
  `target/roadmap-0.0.11-mario/core-validation-test.log` and
  `target/roadmap-0.0.11-mario/core-validation-test.time`.
  The feature-frame fixture passes **2 tests** with **20/20 selected
  declarations covered (100%)** in **2.72 seconds** at **186,464 KiB peak
  RSS**. Its downstream `ModelEvidence` consumer passes all **6 tests** in
  **5.25 seconds** at **202,712 KiB peak RSS**, including a newly imported
  receiver projection of feature observation time. These controls demonstrate
  bounded imported receiver specialization on a compact causal-evidence graph.
  Evidence is retained at
  `target/roadmap-0.0.11-mario/core-features-test.log`,
  `target/roadmap-0.0.11-mario/core-features-test.time`,
  `target/roadmap-0.0.11-mario/core-features-consumer-native.log`, and
  `target/roadmap-0.0.11-mario/core-features-consumer-native.time`.
- [ ] Bound generated-parser construction and validation memory. The staged
  EBNF migration generates 178,989,678 bytes of Rust; workspace Clippy reached
  10,598,908 KiB RSS in its generated-parser process on 2026-12-12. Four Cargo
  build variants retained that same generated source, with fresh LALRPOP work
  taking 45–53 seconds. These shared-machine observations are diagnostic
  evidence, not release benchmark results. Reduce the generated representation
  or construction cost while preserving the authoritative EBNF and parser
  contracts, then measure clean and warm builds against the release budgets.
  Evidence: `target/compiler-push-2026-12-12/pipeline-observations.md` and
  `target/compiler-push-2026-12-12/staged-workspace-clippy.log`.
  An isolated single-entry prototype reduces generated Rust to 82,876,464
  bytes and builds in 54.71 seconds at 5,736,432 KiB peak RSS. Across 5,510
  source/fragment inputs, acceptance and tree/diagnostic hashes now match the
  candidate after normalizing synthetic fragment EOF errors. All 15 existing
  source-parser tests also pass unchanged, including byte spans and large-module
  stack behavior. Production integration is committed as `78c1d1e950`: all 92
  parser-contract tests and all-target Clippy pass, and the integrated parser
  matches the same 5,510 inputs. Full compiler integration and controlled release
  benchmarks remain unverified. See
  [shared-entry evidence](evidence/PARSER_SHARED_ENTRY_2026-12-12.md). A further
  alias-expansion bound (`6c0ee0520`) reduces generated Rust to 32,113,307 bytes;
  all 92 parser-contract tests, strict Clippy, and 5,510-input baseline
  equivalence pass. The measured rebuild/test run took 35.58 seconds at
  2,696,920 KiB maximum process RSS. These remain shared-machine observations;
  final compiler admission and controlled benchmarks are pending. See
  [alias-expansion evidence](evidence/PARSER_INLINE_BOUND_2026-12-12.md).
- [ ] Make every release candidate feature graph warning-clean before expensive
  code generation. In particular, the `validation-union` graph must either
  reach its PostgreSQL batch/transaction operations or exclude them, and must
  reject dead-code drift before building all three release binaries.
- [ ] Partition the Rust compiler test harness so an affected test lane does
  not compile all 8,811 unrelated tests. The focused `commands-build` lane must
  stay below 1 GiB peak RSS; its unpartitioned harness reached about 7.2 GiB
  before executing 380 selected tests on 2026-11-30.
- [x] Stop immediately with an attributed phase and resource diagnostic when a
  declared budget is exceeded.
- [x] Replace per-expression linear provider scans and import-set rebuilding
  with an indexed provider catalog and one import scope per function.
- [x] Emit a 10-second phase heartbeat during low-memory application planning
  so frontend, standard-library, reachability, pruning, and native-image stalls
  are distinguishable before a gate completes.

Focused test interface preparation now indexes source identities without
parsing their bodies, traverses only imports reachable from the selected test,
and resolves source declarations through the shared planning boundary.
The earlier closure measurements (14 tests in 0.52 seconds at 195 MiB, with
795 regions, 50 functions, and 447 lines at 100% coverage) predate the hard
shift away from `.terli` contracts; they are historical evidence, not proof
of the current migration's release budgets. Parsing and interface publication
remain compiler adapters; directory coverage prepares the complete package
by design.

Hosted validation now separates typed orchestration from compiler eligibility.
Classification, source preflight, and candidate-plan generation reuse the
newest compatible typed script runner. One compiler-suite preparation owner
restores the shared Rust cache, builds the exact candidate tools, and prepares
the library harness; downstream owners can only consume that exact cache. This
removes the former classification-time compiler build and its later duplicate.
The compiler crate uses 64 development/test codegen units so low-core hosted
runners do not link and retain 256 fragments while still exposing parallelism.

The first 0.0.11 compiler commit stack is published in
[draft PR #109](https://github.com/terlan-lang/terlan/pull/109), with the EBNF
migration (`3660ce18a18a`) separate from native case inference, PostgreSQL
feature gating, interface verification, and validator-cache reuse. Compiler CI,
Docs CI, and CodeQL Rust started on `bff6ce46aeb9`. The cold classification
job then hit its five-minute limit while bootstrapping from an empty cache;
its final compiler check incorrectly reported success with no classification
output. `15b00f4b1` rejects this false-success path (20 status/output cases),
and `2ec836d9a` probes cached runners without bootstrapping during classification.
A cache miss explicitly enables all validation lanes. Six focused workflow
tests pass. Hosted cold classification passed in 33 seconds on `2ec836d9a`
(job `150637306647`), skipped compiler bootstrap, and selected every validation
lane. CodeQL Actions is also green. This is classification latency, not a
full-gate speed measurement. Full admission and release
readiness remain unproven. The original hosted log is recorded in
`target/compiler-push-2026-12-12/ci-classifier-cold-bootstrap.log` and
`ci-cold-classification-pass.log` in the same directory.

Full admission subsequently passed the source-derived interface gate, then
rejected a focused Rust filter for the removed `evaluated_contract_test`
module (zero tests matched). Commit `e8a25e469` selects focused owners only
from files present in the candidate tree; deleted files still select broad
affected lanes, and live filters still reject zero matches. The full shell
regression suite passes, including renamed destinations, deduplication, and
first-failure propagation. Admission of the updated nine-commit candidate is
running; evidence is `target/compiler-push-2026-12-12/removed-test-owner-regression.log`
and `candidate-nine-commit-admission.log`. No successful full admission is
claimed from the earlier partial run.
The next retry caught formatting in the new classification regression;
`e033a1263` applies the repository formatter. A subsequent run stopped on
disk exhaustion during release-feature checking. After removing stale build
executables, admission resumed against the same ten-commit tree; its log is
`target/compiler-push-2026-12-12/candidate-ten-commit-admission-retry.log`.
The current isolated admission started against the fourteen-commit candidate
`37403c4ee` and has reached the corrected declaration-derived Rust owner
selectors. Subsequent parser and singleton-default fixes are committed separately;
that older admission does not certify the final candidate. Hosted source preflight
and compiler-harness preparation passed on `6c0ee0520`; shard 11 then exposed a
stale nine-export worker-report assertion. `a1d68ac4e` compares against the admitted
worker manifest, with all 218 NativeBoundary tests passing. The full final-tree
admission and hosted suite remain pending.

Hosted source preflight on `e033a1263` identified two further issues: stale
PostgreSQL native-boundary metadata for `batch_execute`, and a release manifest
still requiring removed per-module `.typi` files. Commit `dd0174f0e5` regenerates
the two PostgreSQL artifacts and reports validation failures on stderr; all four
native-artifact tests now pass. Commit `963d8c8058` removes the obsolete summary
column from the release manifest and migrates its Rust consumers. All ten
Terlan checks pass, including the repository inventory, rejection of the old
schema, and missing-source/test/docs cases. Fifteen Rust consumer tests pass
in an isolated harness of the actual quality modules; full compiler admission
remains separate.
Evidence: `target/compiler-push-2026-12-12/ci-native-artifacts-fixed.log` and
`ci-release-manifest-fixed.log` in the same directory.
The ten-commit full admission stopped on another invalid filename-derived
selector: `ts_dom_generator_test.rs` is registered under `ts_dom_generator::tests`.
An audit found 19 changed test files without a matching basename namespace,
including partitioned/aliased modules and PostgreSQL tests excluded from the
validation-union feature graph. Correct test ownership and feature selection
before retrying full admission; do not accept zero-test matches or skip tests.
Evidence: `target/compiler-push-2026-12-12/unmatched-focused-test-owners.txt`.

- [x] Share the Rust-quality validator image between file-headroom and lint
  policies while retaining independent policy results, compiler/runner identity,
  source invalidation, and failure propagation. The shell hook regression suite
  passes; this does not establish a matched end-to-end speedup.
- [x] Replace the obsolete committed-text summary comparison after removing
  `.typi` text artifacts. `terlc interface --check` derives selected interfaces
  and complete validity manifests from source, rejecting missing, corrupt, or
  stale bundle entries without repair. Nine Rust interface tests and the two
  `validation-union` PostgreSQL facade tests pass. Full stdlib generation and
  source verification pass eight Terlan tests with 50/50 declaration coverage
  in 79.46 seconds. The 193,876 KiB parent-process peak is not an aggregate
  memory measurement for its concurrent compiler children. Evidence:
  `target/compiler-push-2026-12-12/interface-verification-rust-tests-final.log`,
  `postgres-command-validation-union-tests.log`,
  `interface-verification-terlan-tests.log`, and
  `shared-policy-cache-tests-current.log` in the same directory.

Acceptance uses matched focused/combined, narrow/broad dependency, cold/warm
cache, and reachable/unreachable native-provider fixtures. Test execution time
is reported separately from compiler planning time.

## P11-2: Parallel self-hosting development

This track preserves forward progress without placing an incomplete compiler
on the production critical path. Rust `terlc` remains the release authority.
Self-host targets are invoked explicitly and cannot be prerequisites of normal
validation or publication. Authority transfer is a later release decision made
only after the self-hosted compiler is functional and convergent.

- [ ] Continue the staged [self-hosting roadmap](ROADMAP_SELF_HOSTING.md) without
  stashing, sidelining, or weakening its parallel work.
- [ ] Make self-hosted compilation consume the same reachable-closure cache,
  phase progress, resource budgets, and regression corpus as the Rust frontend.
- [ ] Require deterministic Rust/self-hosted parser, type, Core IR, and backend
  differentials for every authority transferred in this release.
  **December 14 parser comparison.** The accepted `Expressions.terl`
  still contains legacy record operations and untyped SQL. A scratch
  migration to fields, explicit reconstruction and typed SQL passed
  surface parity on all four accepted modules. Concrete parity passed
  three. The self-hosted image with SHA-256
  `8e182e4773bee66039e0136420e455f987344ba550a08e3258f3c2e9635e8477`
  splits a typed SQL body into ordinary Terlan tokens. This reproduces
  independently with a two-line module ending in a newline.

  ```terlan
  module probe.Sql.
  pub query(): Dynamic -> sql[Int] {select 1}.
  ```

  Both surface oracles agree. The Rust concrete oracle emits
  `sql-raw-text` at bytes 52..60. The self-hosted concrete oracle emits
  `atom` at 52..58 and `int` at 59..60. Keep typed SQL in the corpus and
  compare quoted text, nested comments and interpolation boundaries
  before accepting the self-hosted tokenization.
- [ ] Demonstrate that an unchanged self-hosted unit is compiled once per
  source/dependency identity, not once per command or test root.

## P11-3: Correctness and runtime prerequisites

The primary tracks must exercise and close these release-blocking contracts;
application-level workarounds do not satisfy them.

- [ ] **Mario, 2026-12-13: wrong semantic type in managed continuation
  after compiling identified session selection.** Source check passed.
  The first frozen five-session CSV fixture (before population package
  promotion) compiled but failed in the VM: `error[managed_execution.capture]`
  continuation `11237825625995732387`, capture **8**, invalid immediate
  value for `Managed([102,174,63,76,187,227,192,193,229,234,255,55,211,181,163,169])`;
  `error[tvm.managed.type]: managed reference has the wrong semantic type`.
  Native test 2,388.88 s, 4,921,688 KiB. Direct replay of the preserved
  image reproduced the same diagnostic in **2.22 s**. This is not a
  profitability assertion failure. Compiler lowering vs VM capture
  validation is not yet isolated; no evidence of a Polars data error.
  Run from Mario root (local frozen artifacts, no rebuild):

  ```bash
  source target/goal-continuation-2026-12-13/spy-recovery-SUbfZ5/env
  o="$d/adaptive-yN6s3N"
  cd "$o/repro/mario/validation/identified-session-selection"
  "$TERLAN_VM_RUNNER" run "$o/repro/failure.tvm" \
    --entry paired_replay_binds_both_sources_and_rejects_substitution --test-eval
  ```

  Image SHA-256 `e21255f0d5468cc65dead519477bb017c8cae04503aad9c758ede5fd68676204`.
  Compiler/VM/native worker SHA prefixes `9def3f31`/`eef62283`/`0f19d67c`;
  helper `e3cff7df`. See `$d/toolchain/toolchain.sha256`, `$o/identified.log`
  and `$o/repro/run.log`. For a compiler fix rebuild the frozen source
  using the candidate toolchain, not the old image: from `$o/repro/mario`
  run `make identified-session-selection-test` with matching compiler,
  worker and VM. Require the fixture to pass, retain rejection of actual
  wrong-type references and add a domain-neutral continuation regression.
  Confirmed again after moving the population to a separate package,
  before adding close traces: substitute `o="$d/adaptive-msTUse"` in
  the direct VM command above. Continuation `13023476517463755239`,
  same capture **8**, same managed type bytes and semantic type failure.
  Source check passed; native test took 2,617.86 s (5,011,368 KiB);
  frozen VM replay reproduced in 2.16 s (249,216 KiB). See
  `$o/identified-session-selection-test.log` and `$o/repro/run.log`.
  Image SHA-256 `519b30dcbe8bfd75b86e5090f84f6a70c9760d1307e177a23b25255a44372c1f`.
  The same checksummed image on the newer VM `8faf63d6` reproduced
  continuation `13023476517463755239`, capture 8 and the same type
  mismatch in 0.70 s (234,816 KiB). This rules out a runtime-only
  recovery for that image, not a fix when recompiling. Logs:
  `$d/adaptive-JccKRi/old-image.log` and `$d/adaptive-JccKRi/check-toolchain`.
  **Reduced to a generic constructor losing the compact None layout.**
  From Mario root (no Polars, no actors, no market inputs):

  ```bash
  t=$(realpath ../terlan/terlan/target/debug)
  export TERLC="$t/terlc" TERLAN_VM_RUNNER="$t/terlan-vm" TERLAN_NATIVE_WORKER="$t/terlan-native-worker"
  cd target/goal-continuation-2026-12-13/spy-recovery-SUbfZ5/adaptive-JccKRi/option-capture
  sha256sum -c sources.sha256
  bash cases.sh
  ```

  `cases.sh` checks and tests each case in a fresh temporary tree. For
  a single regression run `"$TERLC" test tests/probe/CaptureTest.terl`.
  `Checkpoint[P,S]` derives `applied: Option[Action]` by matching
  `prior: Option[{Action, Int}]`, calls a recursive function and uses
  `applied` when constructing the result. Both unrelated parameters
  specialize to Int. On compiler `820c0622`, the 10,000-step None case
  fails while parking capture 2 (0.79 s in the first reduced run);
  12 steps fail with the same semantic mismatch at allocation instead.
  The type bytes equal the first 16 SHA-256 bytes of
  `Apply(Option;Named(probe.Checkpoint.Action))`. Both failing images
  have four occurrences of the canonical Some descriptor, none for
  None. Controls in `logs/controlled.log`:
  - Keep identical fields, replace P and S with concrete Int: passes
    with one None descriptor.
  - Keep generics, add an unrelated tested function returning
    `None: Option[Action]`: original and additional tests both pass;
    four None descriptors now appear.
  - Supply Some rather than None: passes even without the None layout.

  In **both** original images the debug continuation origin is
  `generated:trading.backtest.adaptive.SessionSwarmReplay.SessionSwarmReplay/9`.
  Capture 8's `66ae3f4cbbe3c0c1e5eaff37d3b5a3a9` is the SHA-256
  prefix for `Apply(Option;Named(trading.backtest.adaptive.SessionAllocation.SessionAllocation))`,
  the `applied` field. Both images contain 239 occurrences of this
  canonical Some descriptor and zero for None. Inspect retention of
  nullary alternatives after generic specialization and image assembly.
  Do not depend on incidental uses elsewhere to register a layout or
  loosen runtime type checks. All five reduced cases must pass alone.
  Debug compiler `8571910f` with VM `c4285536` and worker `26e7b992`
  independently reproduced the same two failures, three passing controls
  and identical descriptor counts. See `logs/debug.log` and
  `logs/debug-toolchain` inside the reduced case.
  **December 14 reproduction.** The checksummed five-case script on
  tree `6c50454eba1a56a0aa8c1b4ff9733cb89d1a7c03` reproduced both
  failures. The long case failed on capture 2 and the short case failed
  at allocation. Both had four Some descriptors and zero None descriptors.
  All three controls passed. On the narrower compiler tree
  `8c6498c0af5aad3729430225f5870b9260e3ef3b`, the generic cases with
  None stopped earlier during specialization of argument 3. A new
  provider and consumer regression reproduced that error after adding
  structural field registration alone. Check both the argument type
  and the image metadata before rebuilding the frozen session fixture.
  **December 14 candidate.** Tree `d591ca15c94aa2b9e5b09e073ba09262055a2b64`
  passed all five cases in fresh directories. Both generic runs now
  emit four Some descriptors and one None descriptor. The candidate
  registers concrete field layouts, retains the expected Option type
  for None arguments and uses canonical field names in the constructor.
  Three focused tests and 474 related tests passed. The VM still
  rejects a reference with identical storage but a different semantic
  type. The frozen `adaptive-msTUse` selection test passed on this tree
  in 1,606.53 s with 3,476,184 KiB peak RSS. The test bound both inputs
  and rejected substitution, covering all five selection declarations.
  The frozen `adaptive-yN6s3N` variant passed the same test in 1,480.54 s
  with 3,463,144 KiB peak RSS and coverage of all three declarations.
  These times include compilation. Running both original images on the
  candidate VM still failed at capture 8. Both freshly compiled images
  passed on that same VM with the same helper and 256 MiB hard heap.
  See the [image controls and reproduction steps](evidence/SPY_SELECTION_2026-12-14.md).
  The VM on `d5f69b4479f2ec64cc8b6efeddda3d7c597b61d0` independently
  reproduced both original capture errors byte for byte and passed
  both corrected images. All five reduced cases passed again. Both
  generic None cases emitted four Some layouts and one None layout.
  The wrong-semantic-type aggregate regression also passed.
  Repeat both builds and tests on the release tree.
- [x] **Specialize trait-inferred state through a receiver, tuple result
  and generic struct constructor (2026-12-13).** The traced selection
  fixture passed source checking (33.71 s). Native compilation failed
  before VM execution after 2,377.47 s, peak 4,824,128 KiB:
  `error[native_ir.struct_layout_type]: struct
  Apply(trading.backtest.application.selection.IdentifiedSelectionPath.IdentifiedSelectionPath;Named(trading.population.TrendReversionPopulation.TrendReversionPopulation),Named(State))
  has an unsupported field`. The provider implements
  `SessionPopulation[TrendReversionPopulation, TrendReversionState, TrendReversionFailure]`.
  Inspect `IdentifiedSelectionExperiment.evaluate_path[P, S, F]` calling
  `execute[Population, State, Failure]` through the same trait bound.
  The Ok tuple contains a comparison parameterized by Population and
  State. Destructuring it and constructing a path should retain the
  concrete state, not the callee's type parameter name. The diagnostic
  does not identify which field failed. Distinct from the VM failure
  above. Reproduce from Mario root with the frozen toolchain:

  ```bash
  source target/goal-continuation-2026-12-13/spy-recovery-SUbfZ5/env
  o="$d/adaptive-61n3n1"
  cd "$o/repro"
  sha256sum --quiet -c source.sha256
  cd mario
  make identified-session-selection-test
  ```

  See `$o/check`, `$o/trace.log`, `$d/toolchain/toolchain.sha256`.
  Require a domain-neutral native regression with different caller and
  callee binder names, imported trait implementation and concrete nested
  state projection. Verify the original fixture with matching candidate
  compiler, worker and VM. Do not relax layout checks.
  Follow-up source-only measurements (2026-12-13, compiler SHA-256
  `4a54b8a2` prefix, concurrent compilation and replay): the expanded
  identified fixture with scheduled attribution passed in 41.30 s
  (314,376 KiB). `make spy-selection-check` took 145.98 s (526,876 KiB)
  to check the application source directory. Profile single-file and
  directory checking separately under controlled load; these inputs
  differ and this is not an isolated regression measurement. Logs in
  `$d/adaptive-4L27sg/{check,selection-check,check-toolchain}`. Neither
  source check exercises native layout lowering.
  Recompiled the scheduled fixture on the newer development toolchain
  (compiler `820c0622`, VM `8faf63d6`, worker `96852d9a`). Still fails
  before test execution with exactly the same `Named(State)` layout
  diagnostic, after 1,462.48 s and 4,766,924 KiB peak RSS. The Polars
  helper was not exercised by this failure. Use the reproduction above
  with `o="$d/adaptive-JccKRi"` and override the three tool paths with
  the candidate under test. Logs: `$o/{check-toolchain,identified.log}`;
  the preserved `repro/source.sha256` digest starts with `14cb5ce4`.
  **Fast domain-neutral reproducer, no Polars or trading dependencies.**
  From Mario root, set absolute paths to a matching candidate trio:

  ```bash
  t=$(realpath ../terlan/terlan/target/debug)
  export TERLC="$t/terlc" TERLAN_VM_RUNNER="$t/terlan-vm" TERLAN_NATIVE_WORKER="$t/terlan-native-worker"
  probe=target/goal-continuation-2026-12-13/spy-recovery-SUbfZ5/adaptive-JccKRi/trait-path
  bash "$probe/reproduce.sh"
  bash "$probe/controls.sh"
  ```

  The imported implementation is `Source[Counter, Reading, Failed]`.
  `evaluate_path[P, S, F]` calls `execute[Population, State, Failure]`
  and destructures its Ok tuple to construct `Path[P, S]`. Source check
  succeeds. Native test fails in 2.59 s on `820c0622` (test alone);
  debug check + test in 11.53 s identifies the field `sample` as
  `Sample[Counter, Named(State)]` instead of `Sample[Counter, Reading]`.
  Fresh-tree alpha-renaming controls on `820c0622`:
  changing only the callee's `State` to `InnerValue` changes the error to
  `Named(InnerValue)`. Renaming the nested Sample declaration's variable
  alone leaves `Named(State)`. Naming the caller's variable `State` or
  giving both methods `InnerValue` passes and reads 7. Inspect binder
  substitution at the receiver result boundary, not just record layout.
  Require all five variants to pass independently; name equality is not a
  legitimate type constraint. See `controls.log`, `debug.log` and
  `sources.sha256` (manifest digest prefix `91e8c499`) under the probe.
  **December 14 reproduction.** Both the checkpoint candidate
  `d591ca15c94aa2b9e5b09e073ba09262055a2b64` and the combined development
  tree `2312f4e8c58bdff0bac4267658ec3192eac2aa93` reproduced the same
  three failures and two successes. The combined build identified
  `sample` as the field retaining the callee's type parameter.
  **December 14 candidate.** Tree `0e4e588e85b3b97036e822b3c5121c4f332ae71c`
  defers an early cast when a nested output parameter has no explicit
  type argument and occurs in no value parameter. Generic specialization
  can then recover the output from the trait implementation. Four focused
  tests and 498 related tests passed, including an imported provider
  regression that reads 7 through the tuple and constructed path.
  All five original naming variants now read 7. Six related branch cases
  and four projection cases also passed on this tree.
  **December 14 scheduled selection.** Rebuilding `adaptive-JccKRi`
  with that candidate passed the earlier state layout failure but
  stopped after 1,108.49 s at 3,462,488 KiB peak RSS. The two
  `native_ir.collection_value` errors in specializations of
  `SessionBacktestDriver.resume/6` have `Named(StrategyFailure)` in
  the expected strategy error payload. The `SessionStrategyFailed`
  constructor returns a different managed type. This affects both
  `TrendReversionPopulation` and `IdentifiedSelectionTest`. Eight
  dependent calls lack continuation profiles. Trace the result-only
  failure parameter through the `SessionOpeningFsm` bound and the
  constructor before changing profile convergence. No test body ran.
  The separate four-session trace below exhibits the same unresolved
  parameter before budget exhaustion. For `SessionTargetStrategy`,
  `execute_next_session` has a structural `some` tuple for setup and
  `Int` for failure. The nested `resume` retains the tuple and loses
  the failure type. The moving-average instantiation keeps `Int` across
  both calls with a `Unit` setup. Small two-bound tests using a named
  Option, a nested field inside Some and a user-defined union passed.
  Those examples do not reproduce the structural tuple at that boundary.
  **December 14 original traced selection.** The [unchanged 61n3n1
  fixture](evidence/IDENTIFIED_PATH_2026-12-14.md) passed with 20/20
  declarations covered on tree `d5f69b4479f2ec64cc8b6efeddda3d7c597b61d0`.
  The development build and test took 1,331.00 s at 3,525,836 KiB peak RSS.
  Direct VM replay of its image passed in 7.29 s at 274,560 KiB. Both
  source substitutions were rejected. The imported trait regression,
  all five naming controls and ten projection and branch controls also
  passed. The scheduled attribution fixture has a different manifest.
  Its first run on `50ba0a297a5ddb602f36f0f531e19634f937d8c1` ended
  on SIGTERM during host memory pressure. It produced no test result.
  The [scheduled attribution retry](evidence/SCHEDULED_SELECTION_2026-12-14.md)
  on the same tree passed with 26/26 declarations covered. The original
  2,723-file manifest matched before and after testing. The development
  build and test took 1,300.17 s at 3,585,100 KiB peak RSS. Direct replay
  of the generated image passed in 2.70 s at 291,648 KiB. Both scheduled
  reports matched their controls and a changed policy produced no report.
  Repeat the identified and scheduled fixtures on the final release tree.
- [x] **Check packaged CLI execution contracts (Mario, December 14).**
  From Mario root, set `w=$PWD/target/goal-continuation-2026-12-14/spy-QtYF7l`
  and use an absolute TERLC path with its matching VM and worker.
  In `$w/args-nested`, `"$TERLC" check src` passed but
  `"$TERLC" build . --target terlan-vm --release` failed on release
  `a92106dc` with `native_ir.unlowered_suspension_context` (0 suspending
  calls, process-yield=true) under `native_ir.call_profile_missing` in
  main/0. The source prints a case over Arguments.get(0) directly.
  In `$w/args` the separate bindings build. Run `_build/bin/args-probe`
  with no arguments, `equal-sleeves`, then `unknown`: the argument
  counts and values print correctly, but all host statuses are 0 while
  the Int branches return 2, 0, 3 respectively. Clarify whether Int main
  controls process status and test that contract. Mario independently
  rejects a non-report even if the launcher exits successfully.
  Both findings also reproduced with the optimized selector compiler
  `e801372a` and matching VM and worker in `$w/cert`.
  The [packaged CLI checks](evidence/PACKAGED_ARGUMENTS_2026-12-14.md)
  isolated the failure to the nested conversion of `Arguments.count()`.
  The case over `Arguments.get(0)` built on its own. Both original examples
  passed on candidate tree `5b3f4b5f`. A successful Int entrypoint exits
  with status zero. An explicit exit request accepts codes 0 through 255
  and rejects out-of-range values. Both standalone regressions passed.
- [ ] **Verify selector fixes in the distributed tool trio (Mario, December 14).**
  Candidate evidence above is tree-specific. The local validation release
  (`terlc a92106dc`, VM `565c66b9`, worker `40cc21e1`) and 21:12 debug
  (`d9cb6eee`, `95f1f01f`, `0fb44fd4`) still fail the original, callee-only
  and sample-only trait-path controls, option-capture cases and both
  gated-prefix scripts. Respectively: `native_ir.struct_layout_type`,
  `managed_execution.capture`, `native_ir.call_profile_missing`. Not proof
  of a regression on the successful tree. Before shipping, run all four
  unchanged scripts above/below with one release trio and require every
  variant to pass. Logs and tool hashes in Mario
  `target/goal-continuation-2026-12-14/spy-QtYF7l/{,dev/}adaptive-*.log`
  and `{toolchain,dev}/sha256`.
- [x] **Infer the projected payload of an optional generic record in
  a pre-call binding (Mario, 2026-12-13).** The latest paired runner
  test with the alternative last close and additive selector failed
  before either test scenario ran. After 1,037.97 s (4,730,072 KiB),
  `native_ir.call_profile_missing` reported secondary convergence errors.
  The first failures in the two specialized SessionSwarmReplay/9
  constructors were `error[native_ir.call_gate_prefix]: cannot infer
  prefix “applied”`. The earlier passing fixture used a different prior
  checkpoint representation. This is distinct from the missing None
  descriptor at runtime. Fast isolated regression from Mario root:

  ```bash
  t=$(realpath ../terlan/terlan/target/debug)
  export TERLC="$t/terlc" TERLAN_VM_RUNNER="$t/terlan-vm" TERLAN_NATIVE_WORKER="$t/terlan-native-worker"
  cd target/goal-continuation-2026-12-13/spy-recovery-SUbfZ5/adaptive-9EdgCY/gated-prefix
  sha256sum -c sources.sha256
  bash cases.sh
  bash projection.sh
  ```

  Single case: `"$TERLC" test tests/probe/CaptureTest.terl`. Compiler
  `820c0622` reproduced the compile failure in 1.43 s. In a generic
  constructor the local preceding a recursive call is
  `let applied = case prior { None -> None; Some(previous) -> Some(previous.pending) };`.
  The scrutinee is `Option[Checkpoint[P,S]]`, pending is always an
  Action, and both parameters specialize to Int. Isolated controls:
  - A separate generic Prior[A,B] record fails too. Removing the if
    gate yields `native_ir.call_prefix` and dumps the failed Case IR.
    Reversing branch order or using a typed empty() does not resolve it.
  - A fully concrete constructor, direct option input, or replacing
    the field projection with a literal Action passes.
  - A concrete Prior record or tuple in the still-generic constructor
    gets through compilation but hits the separate missing None layout
    at allocation. Require both compile and runtime checks.

  See `controls.log`, `projection.log`, and the enclosing directory's
  `paired.log` and `repro/source.sha256` (prefix `0b3501b7`). For the
  original full gate run `make session-swarm-runner-test` from
  `../repro/mario` with matching tool overrides. Inspect prefix inference
  in `native_ir/control/gated_call.rs` and ungated lexical case typing.
  **December 14 recheck.** On `8c6498c0af5aad3729430225f5870b9260e3ef3b`
  all ten reduced cases compiled. Six failed at allocation, including
  the ungated control. On `d591ca15c94aa2b9e5b09e073ba09262055a2b64`
  all six cases in `cases.sh` and all four in `projection.sh` passed.
  The old prefix diagnostic no longer reproduces in these examples.
  The full paired runner on `0e4e588e85b3b97036e822b3c5121c4f332ae71c`
  passed the prefix step, then stopped after 798.44 s at 2,975,052 KiB
  peak RSS. Both specializations of `SessionBacktestDriver.resume/6`
  reported the same unresolved `Named(StrategyFailure)` payload as
  the scheduled selection above. Neither scenario executed.
  The named-Option input change on tree
  `59288762613d30fd1124c4d26080475111078dec` passed three focused and
  562 related tests. The unchanged paired test still failed after
  807.00 s at 2,955,492 KiB peak RSS with the same two payload errors
  and nine dependent calls. Its checked module cache contains both
  `std.core.Option` and the `SessionOpeningFsm` conformance. The
  catalog expands transparent aliases before matching the bound.
  Verify inference against the expanded provider head as well as
  the named form before repeating the economic checks.
  The scheduled selection on the same named-Option tree finished
  after 1,211.18 s at 3,443,624 KiB peak RSS. Both specializations
  of `resume/6` still retained `Named(StrategyFailure)`. Eight
  dependent calls failed and the test body did not run.

  A separate native regression passes source checking with either
  `wrap(value: Reading): Some[Reading]` or `Option[Reading]` returning
  `Some(value)`. The former constructs a tagged tuple even though its
  native signature selects the Option layout. Matching it as Option
  fails with `if_clause`. The latter constructs the selected layout
  and returns the expected field. Verify both native paths and rerun
  the full paired runner before closing this item.

  **December 14 variant checks.** Tree
  `c7cbddc7c2ffa3f19805a5c146e0d97641dc3562` passed three focused
  and 588 related tests. All six cross-package Option probes ran
  successfully, including a helper returning only `Some[Reading]`.
  The same source shape with user tags `probe_missing` and
  `probe_present` still fails. A helper returning `Present[Reading]`
  passes checking but produces `if_clause` when passed to a function
  accepting `Missing | Present[Reading]`. A local binding and a generic
  forwarding function reproduce this failure without trait dispatch.
  Passing the constructor directly or declaring the helper's wider
  result succeeds. Preserve exact matching and evaluate the producer
  once when converting the tuple to the receiving union layout.

  Tree `50ba0a297a5ddb602f36f0f531e19634f937d8c1` passed five focused
  and 1,682 related tests with one ignored. The provider test recovers
  the result-only witness from both arms of an expanded input alias
  and rejects mismatched payloads and unrelated tags. The full Mario
  runs remain necessary to check the actual strategy and state types.
  The earlier Option return fix alone (`c7cbddc7c`) also failed in the
  paired swarm run after 936.45 s at 2,955,212 KiB peak RSS. The two
  unresolved failure payloads and nine dependent calls persisted.

  A diagnostic replay on tree `970f1f8bc86faef6949b9a993859188f6233330b`
  loaded 452 checked modules from the paired run (combined SHA-256
  prefix `1e9291da64d1`) and the three traced arguments of the
  four-session `resume/6` specialization (prefix `e10508503b56`).
  Direct unification matched the strategy and state. Only the third
  argument failed. The call supplied the tagged tuple for
  `Some[ControlTarget]` and the conformance declared the expanded
  union for `Option[ControlTarget]`. Refining the bound on the
  expanded tree recovered both the exact provider input and
  `StrategyFailure = Int` in 0.95 s including deserialization.
  Substituting a Boolean payload left the failure type unbound.
  The diagnostic exercises the inference step only.

  The expanded compiler passed all six cross-package Option probes.
  Two exact matches that now pass source checking still failed when
  executed. Matching a record inside `Some[Reading]` raised
  `tvm.managed.owner`, and matching `Some[Bool]` with both literal
  arms raised `if_clause`. Check tag and payload offsets in both the
  exact tuple and Option representations. Keep actor ownership checks
  enabled and require the guarded and incomplete cases to fail checking.

  On tree `d5f69b4479f2ec64cc8b6efeddda3d7c597b61d0`, six focused
  and 1,683 related tests passed. The one ignored test also passed
  separately in 1.83 s at 166,872 KiB peak RSS. The same native-codegen
  harness ran `syntax_output_accepts_release_core_collection_contracts`
  with `--ignored --exact` for Map, List, Set, Iterator, Index, Iterable
  and Enumerable. The native object test
  `exact_variant_flows_into_a_union_parameter` verified the user-tagged
  tuple through a helper and a local binding. The absent arm also
  returned its expected value. Six standalone probes passed. Reordered
  arms and two different consumers of the same local value each ran
  the effectful producer once. The compiler rejected a Boolean where
  the receiving arm requires an integer.

  Three of four cross-package probes passed. A helper spelling the
  return type as `{Atom["probe_present"], Reading}` failed with
  `native_ir.cast_check`. Renaming the payload labels also reproduced
  the failure. Verify the exact source representation and each payload
  type before constructing the receiving union. A separate probe
  used an undeclared bare name as a tuple tag. The grammar requires
  `Atom["probe_present"]` or a declared singleton. Source checking
  accepted the unknown identifier and native lowering later reported
  an unavailable capture. The explicit atom still reproduces the
  representation failure.

  **December 14 projection checks.** On compiler tree
  `5fa7e30bcf08597974972e1a364449dbe181a48d`, all four cross-package
  probes passed. Unnamed, renamed and explicit literal tuple producers
  each ran once. Native inference and lowering require a unique matching
  tag and compatible payload layouts. Both reject incompatible payloads
  in the regression suite. Four undeclared tag probes failed during
  source checking. Both declared forms ran successfully.

  Local equality and inequality now use the checked receiving layout.
  The script controls included a local generic `Entry[T]` alias shadowing
  the implicit `std.vm.Process` import. Eight valid scripts ran and
  the incompatible comparison failed with `type_mismatch`. All 15
  focused tests and 1,691 related tests passed. The release-scale
  collection test passed separately with `--ignored --exact`.

  The [exact Some replay](evidence/EXACT_SOME_2026-12-14.md) passed on
  tree `0d92f1c4df68e30723b3a3c73f2eddfe197428e5`. The record returned 7
  and both Boolean arms returned their expected values. Three incomplete
  matches and the invalid payload still failed source checking. The
  projection follows the physical location of the tag. No actor ownership
  checks changed. The cross-package label failure remains a separate gate.

  On the earlier tree `c7cbddc7c2ffa3f19805a5c146e0d97641dc3562`,
  scheduled selection failed after 873.58 s at 3,444,472 KiB peak RSS.
  The two `SessionBacktestDriver.resume/6` specializations still reported
  `Named(StrategyFailure)` with eight dependent call failures.

  **December 14 full replay.** The [unchanged swarm test](evidence/SESSION_SWARM_2026-12-14.md)
  passed on `50ba0a297a5ddb602f36f0f531e19634f937d8c1` with 12/12
  declarations covered. The development build and test took 1,048.67 s
  and peaked at 3,060,644 KiB RSS. Continuous, incremental and resumed
  execution agreed. The alternative final close and additive selector
  also ran. All six reduced cases and all four projection variants
  passed on the same tools. Keep the identified selection gate separate.
- [x] **Attribute the native generic specialization limit on a finite
  single-member control (Mario, 2026-12-13).** The four-session
  `MovingAverageControlTest` passed source checking in 43.15 s but
  `make session-control-test` failed after 636.70 s (2,896,660 KiB peak)
  with `error[native_ir.generic_budget]: module exceeds 128 generic specializations`.
  No test body ran. This is a compile-time limit, not a failed economic
  parity assertion or the managed capture failure. Reproduce from Mario:

  ```bash
  source target/goal-continuation-2026-12-13/spy-recovery-SUbfZ5/env
  o="$d/adaptive-qCoaEJ"
  cd "$o/repro"
  sha256sum --quiet -c source.sha256
  cd mario
  make session-control-test
  ```

  See `$o/check`, `$o/control.log` and `$d/toolchain/toolchain.sha256`.
  In `native_ir/generic_specialization.rs` the hard cache bound precedes
  `budget.reserve`. Diagnose module, growing template, distinct keys and
  instantiation chain before changing limits. Distinguish legitimate
  finite fan-out from duplicate keys or runaway specialization. Add a
  domain-neutral regression and retain bounded failure for pathological
  graphs. Require the unmodified four-close fixture to execute.
  **December 14 diagnostic candidate.** Tree
  `cec62390f2be9be5fb2f53271c8e2bf350ac4f57` reports the module,
  distinct keys, largest templates and the chain of first callers on
  exhaustion. The 128-key ceiling remains in force. Two focused tests
  and 518 related tests passed. The unmodified four-session control
  reached the limit again after 451.24 s at 2,180,312 KiB peak RSS.
  `trading.population.MovingAverageControl` had no earlier bodies and
  128 distinct keys across 53 templates. The largest template had five.
  The first rejected request was the fifth call specialization of the
  two-argument `ClosingSessionBacktestState` constructor. It came through
  `start_members`, `execute_session`, `complete_session`,
  `prepare_and_complete_session`, `complete_prepared_session`,
  `observe_closing_bar` and `observe_closing_market`. Compare the original
  argument types with the instantiated parameter types before concluding
  how many distinct bodies are necessary. No economic assertions ran.
  **December 14 trace.** With diagnostic logging only, tree
  `e53e75df8eefd24879348477376d0cc072d6b422` reproduced the limit after
  481.62 s at 2,180,236 KiB peak RSS. Including the rejected call, the
  first 129 argument keys represent 127 distinct tuples of template,
  instantiated parameter types and generic arguments. The two duplicates
  are constructors for the active and closing session states. Replacing
  expanded structs in those tuples with their fully qualified names in
  an offline comparison produced 112 keys. That count is a hypothesis
  for this prefix only. Check declarations before sharing any body and
  retain distinct generic arguments, owners, field names and visibility.
  **December 14 controls.** Tree `527da273845c08c572472c0f04abf5b0b0a35f5c`
  accepts named atoms passed to an `Atom` parameter of a generic function.
  Nine positive scripts ran and two invalid arguments failed checking.
  A control using 129 named atoms with the same `T = Int` still exhausted
  the limit. On `65abc5cdbc6d07e19f1c1dd02d27ef19cd45ec95` the compiler
  regression emits one function for that signature. Four focused and
  557 related tests passed, including rejection of 129 distinct types
  and separate result layouts for explicit and inferred type arguments.
  All eight CLI controls passed. Native IR for the 129-atom script
  contained one body, while two different values of the generic type
  parameter retained two bodies. A separate script returned the actual
  atom passed on each call. Its two named atoms and union-typed expression
  used three bodies before reuse and one afterwards, with identical values.
  The unchanged four-session test on the same tree still exhausted
  the budget after 524.85 s at 2,179,624 KiB peak RSS. The largest
  per-template count fell from five to four. The first rejected call
  moved to the third `ClosingSessionBacktestState` validation method
  specialization. The four-session economic and coverage checks remain
  required.
  **December 14 declared record comparison.** On tree
  `1232a7a69943f42ad5b5450ae143ed4453ef5e1f`, five focused tests,
  560 related tests and eight CLI controls passed. The unchanged
  four-session test passed the 128-specialization limit with exact
  declared record matching. It stopped after 753.92 s at 2,919,680 KiB
  peak RSS during native lowering. Two `SessionBacktestDriver.resume/6`
  specializations retained `Named(StrategyFailure)` in a strategy
  error payload, with seven dependent call failures. The paired swarm
  and scheduled selection tests encounter the same unresolved type.
  The economic assertions and coverage checks have yet to run.
  On `c7cbddc7c2ffa3f19805a5c146e0d97641dc3562` the four-session
  run failed after 1,001.58 s at 2,918,936 KiB peak RSS. Its complete
  diagnostic matched the previous tree byte for byte. Correcting the
  Option return layout alone leaves the missing strategy type unresolved.

  **December 14 verified control.** Tree
  `50ba0a297a5ddb602f36f0f531e19634f937d8c1` passed the
  [unmodified four-session control](evidence/SESSION_CONTROL_2026-12-14.md)
  in 1,100.69 s including compilation, with 3,000,600 KiB peak RSS.
  All five declarations were covered. The test checked execution state
  at each close, the 80-unit position, next-target changes, the gate
  and rejection of a changed mandate. The 128-key ceiling and the
  bounded-failure regression remain in force. The paired swarm and
  scheduled selection have independent gates.
- [x] **Clarify and expose portable FileError construction for external
  providers and deterministic error fixtures (Mario, 2026-12-13).**
  Confirmed with development compiler `4a54b8a2` from `128332928` and
  earlier `9def3f31`. `std.io.File` defines `FileError includes Error`
  but no exported constructor. External `FileError(NotFound, "missing",
  "evaluation")` reports that named fields are required; the suggested
  `FileError {code: NotFound, message: "missing", path: "evaluation"}`
  is forbidden outside the provider. The named form is correctly sealed;
  do not grant general access to private representations. Provide a
  public constructor if supported, or document the intended public
  evidence API and diagnose the missing constructor directly. Require
  a cross-module regression for inherited code/message and local path.
  Reproduce with `terlc check` on the two standalone probe files in
  Mario `target/goal-continuation-2026-12-13/spy-recovery-SUbfZ5/adaptive-zWKX3j/`
  (see `check-toolchain`, `Positional.log`, `Named.log`, `actual.log`).
  From `packages/trading-evaluation`, check
  `tests/trading/evaluation/ExecutionAdmissionFixture.terl` together
  with `tests/trading/evaluation/BacktestRiskComparisonTest.terl`.
  The report receiver passes independently; the file-error fixture
  prevents the combined publication test from compiling.
  **December 14 candidate.** Tree `c289a4ad34fa9318f128796e5fbffcaa86ec0c5e`
  adds a public positional constructor. The new file test verified the
  inherited code and message and the local path on both runs. Thirteen
  existing tests failed in a fresh directory. With `target/` present,
  all 40 passed. After rebuilding the embedded interface, the external
  positional probe passed and the named probe retained the expected
  private construction diagnostic. Both Mario files passed together in
  8.58 s. The rebuilt compiler also passed all 40 file tests.
  Tree `952410e8b8a20a52dd9a0769f362f743b0b493cc` prepares the parent
  directory in each test that needs it. All 40 passed from a clean start
  in 28.49 s with an empty compiler cache.
  On tree `d5f69b4479f2ec64cc8b6efeddda3d7c597b61d0` the original
  external positional probe passed and the named probe still reported
  the private construction error. Both Mario files checked together in
  15.29 s. With an empty cache and no `target/` or `_build/`, all 40
  file tests passed in 11.04 s, including the cross-module check of
  code, message and path.

- [x] Preserve keyed record aliases with an optional trailing comma in CoreIR.
  `{name: String, count: Int,}` lost its type body and broke native layout
  resolution inside generated model queries. Regression coverage lives in
  `syntax_output_lowering_to_core_records_compound_core_type_payloads`.
  On tree `ae786952af8cd3508ddfcc23e0906a97d26db5f8`, both spellings
  produced identical CoreIR with `name: String` and `count: Int` in order.
  Both direct-call scripts ran and printed the expected value.
- [x] Support callback fields in native script constructors. With
  `type Measurement = {name: String, count: Int,}.` and
  `struct Sink { callback: (Measurement) -> Unit }.`, passing a matching
  function as `Sink(callback = check)` inside `Box(value = ...)` fails with
  `native_ir.constructor_control_field`. Even a standalone binding
  `let sink = Sink(callback = (item: Measurement) -> check(item));` fails
  with `native_ir.unsupported_application_function`. Verify both forms
  invoke the stored callback in a non-web consumer.
  **December 14 isolation.** All 16 scripts passed source checking on
  tree `d5f69b4479f2ec64cc8b6efeddda3d7c597b61d0`. Calling the function
  directly succeeded for an integer, a nominal struct and the keyed
  alias without its trailing comma. With the comma, `emit-core` showed
  a missing alias body on this older tree. The twelve constructor cases
  failed with and without the comma, including the integer-only controls.
  In CoreIR the nested call contains a function reference and the local
  call contains a lambda. Check both through `ConstructorCall` and verify
  the extracted callback runs with the original measurement.
  **December 14 native execution.** On tree
  `ae786952af8cd3508ddfcc23e0906a97d26db5f8` the native object test
  executed a named field and a capturing lambda. All 20 scripts checked.
  Four direct calls and five lambda cases printed the expected value.
  All ten named callbacks stored in records reached the VM but failed
  with `native_transition_capacity` when the callback printed. A pure
  integer callback stored in a record ran successfully. A separate
  `let callback = check` control lost the script result type. Require
  execution of the suspending callbacks before closing this item.
  **December 14 execution retry.** On tree
  `1e3fe5e1b668efcf3a80e0236568b4e7be795d54`, all 20 scripts checked,
  ran and printed the expected value. This includes the ten named
  callbacks that previously failed on their console transition. Keyed
  aliases with and without the trailing comma emitted identical CoreIR
  bodies. All 23 focused tests, 1,747 related tests and the separately
  invoked release collection contract passed.
- [x] Preserve the checked argument layout when a function alias is
  called before another suspending operation. On the same tree, five
  of six additional alias scripts ran successfully. With the keyed
  `Measurement` above and `check(item: Measurement): Unit` printing
  `item.name`, this sequence failed with `native_ir.call_profile_missing`
  because scalar lowering received an untyped map.

  ```terlan
  let callback = check;
  let _result = callback({name: "verified", count: 7});
  println("done").
  ```

  Dropping the result binding still failed. A direct call, a let-bound
  record, a string argument and a call through an unused alias's original
  function all passed. Require exactly two output lines in order,
  `verified` and `done`, for both failing forms.
  **December 14 verification.** On candidate tree
  `c0106ef51055a9139c5f861b3eac3e8dad583157`, specialization used
  the callable's checked parameter type for the keyed argument. Both
  failing forms printed exactly those two lines in order. All 20 callback
  scripts, six alias scripts and six sequencing cases checked and ran.
  The 24 focused tests, 1,748 related tests and the separately invoked
  release collection contract passed.
- [x] Resolve imported generic struct patterns in native error branches.
  A module exporting `pub struct AfterCommitError[T] { value: T, cause: Error }.`
  returned `Result[T, AfterCommitError[T] | Error]`. In the inventory consumer,
  `Err(AfterCommitError {value: saved, cause: reason})` passed type checking
  for a concrete warehouse snapshot but native lowering failed with
  `native_ir.record_identity` reporting an undeclared record variant.
  With a generic tagged tuple instead, the same post-commit failure path
  compiled but hit `tvm.managed.aggregate_field` when returning the saved
  snapshot and listener error together. Test inferred and explicit type
  arguments on that constructor.
  **December 14 two-package controls.** On tree
  `5fa7e30bcf08597974972e1a364449dbe181a48d`, the tagged tuple passed
  all four combinations of `case` or `when` and explicit or inferred
  constructor arguments. Each test checked the saved name and count
  and the listener error code and message. The struct lost its field
  types to `Dynamic` in all four checks. Passing the two bindings to
  a typed helper let both constructor forms reach native lowering,
  where `native_ir.union_source` rejected the applied record. Keep the
  struct and original consumer checks open.
  With Turlo's `Loaded[WarehouseKey, Warehouse]` declarations, both
  tuple constructors also passed direct failure and recursive listener
  delivery. The listener list contained an accepting listener, a rejecting
  listener and a final listener with a distinct error. The test verified
  the saved key, label and revision and the first failure's code and
  message. These two-package tests run without a database. The current
  inventory consumer uses a cause-only error, so its existing test cannot
  establish that an error preserves the saved snapshot.
  **December 14 compiler validation.** On tree
  `eef0b0bca09f94e87bcb4644f6316836d1be9998`, all 18 two-package
  programs passed both checking and native execution. The ten struct
  programs include the two typed helpers. The other eight cover the
  tagged tuple. Both constructor spellings preserved the saved snapshot
  and the first rejection through recursive listener delivery. All 31
  focused tests, 1,711 related tests and the separate release collection
  contract passed. Confirm the original database consumer separately.
  In a private copy of Turlo's inventory example, restoring the generic
  error and checking the returned warehouse at both listener failures
  passed `terlc check scripts/VerifyCommit.terls` with the locked PostgreSQL
  dependency. The database target stopped parsing `Tasks.terl` before
  migrations. This run establishes no database behavior.
  **December 15 database verification.** Integrated test-profile tree
  `10b5f99d86d2e730c53470f20fbb01d94fc02add` passed Turlo's
  `make test-events-db` with the saved value and cause in a generic struct
  (99.01 s), a generic tagged tuple with inferred arguments (53.99 s)
  and the same tuple with explicit `[T]` (54.67 s). Both failure sites
  checked the warehouse key, label, revision and the listener's error.
  The current cause-only implementation passed separately (59.00 s).
  Each run applied 11 migrations and checked the schema against a fresh
  PostgreSQL instance. The private copies use migrated receiver headers,
  including three implementations in the verification script.
- [x] Recognize a zero-argument callback after a refutable binding in
  a conditional branch. Turlo's `make test-events-db` stopped at the
  empty parameter list in `fork[A](item, () -> apply_one[A, B](...))`
  at `Tasks.terl:102:40`. The lexer treated the semicolon after
  `when { ... } else { ... };` as a clause boundary. The previous lexer
  failed two of 36 tests with the new controls. On candidate tree
  `1f427d74d3edb0dfd4b2dfeed1b3912bd8f6bd88`, all 36 passed and strict
  all-target lexer Clippy passed. Verify the complete inventory target.
  - [x] Recheck the callback with the migrated inventory fixture. On December
    15, tree `701e14bd6f9be9f57146220e6fa5c3e363a585f1` passed 36 lexer
    tests and strict all-target lexer Clippy. The checker reached the call
    to `spawn_detached()` at `Tasks.terl:143:17` on opaque `Process.Entry`.
  - [x] Repeat with the detached-process and request-deadline APIs integrated.
    The earlier isolated tree lacked both. Its database target applied 11 migrations
    and validated the schema before `PostgresSessions` failed on `Deadline`
    and `RequestContext.deadline`. See `../_validation/method-and-lexer-2026-12-15`.
    Tree `10b5f99d86d2` passed the task check and all four inventory runs
    above. `make test-parallel` verified ordering, cancellation, deadlines,
    caller reuse and bounded concurrency. `make test-events` also passed.
    With test-only fixes on top of that snapshot, tree `bc7b0093f129`
    passed 144 selected Rust tests and 14 inference scope tests. The HTTP
    recovery fixture explicitly fails after spawning its child because an
    empty mailbox now waits for input. Cancellation remains covered separately.
  - [ ] Repeat the inventory checks with the release tools. The integrated
    snapshot includes unpublished runtime work. Local source, fixtures,
    hashes, logs and replay are in `../_validation/turlo-commit-2026-12-15`.
- [x] Preserve a nested `Error` in a tagged tuple returned through a union.
  In a standalone script, define
  `type AfterCommitError = {Atom["after_commit_error"], cause: Error}.`.
  In a generic `attempt[T](value: T): Result[T, AfterCommitError | Error]`,
  map `Err(reason)` from a failing `Result[Unit, Error]` to
  `Err(AfterCommitError(reason))`. Calling `attempt[Int](1)` and matching
  the wrapped reason fails with `tvm.managed.type`. The same script passes
  with a non-generic `struct AfterCommitError { cause: Error }.`.
  **December 14 reproduction.** On `0e4e588e85b3b97036e822b3c5121c4f332ae71c`
  both a generic function and a concrete Int function failed. Reversing
  the union order also failed. Omitting the union, skipping the payload
  read or comparing the nominal wrapper's cause by value passed. NativeIR
  stores the whole tagged tuple in field zero of the mixed union. The
  pattern bound that tuple as the cause. The equality diagnostic confirmed
  a tuple semantic ID starting with `c83de313` where the actual error's
  ID starts with `893cdd17`. Preserve the VM's type check.
  **December 14 candidate.** Tree `32b658e04cf23d9a28c7f969a7c46da2829a35a6`
  selects the physical union variant and projects the stored tuple before
  matching the tuple fields. One focused Rust regression and 532 related
  tests passed. Ten native scripts passed, including both field reads and
  equality, concrete and generic callers, reversed union order, a different
  union member, two payload fields and a mismatched literal. The direct
  tuple and nominal equality controls also passed. The VM is unchanged.
  The later tree `d5f69b4479f2ec64cc8b6efeddda3d7c597b61d0` passed the
  same ten scripts with separate fresh caches. Each printed `verified`.
  The generic script checked both the delivery code and the original
  message. The Rust regression
  `boxed_tuple_pattern_reads_the_payload_inside_the_member` also passed.
- [ ] Check PostgreSQL pool lifetime in long-lived native actors. On a single
  actor, repeatedly open a pool with the same URL, run a transaction reading
  `SELECT 1` and discard the pool. The sixteenth iteration returned OS error 24
  (too many open files) in the local capability worker. Pool handles are
  actor-owned with no explicit release operation. Verify a bounded lifecycle
  without sharing connections across actors. Turlo uses one actor-local pool
  for repeated work.
- [ ] Specialize list casts inside generic struct literals. With
  `Group[T] { #parts: List[GroupPart[T]] }`, constructing a singleton list
  inline in the field leaves `Named("T")` in the native list cast even when
  the member is specialized to String. This produces
  `native_ir.collection_value`. A local binding for the list works.
  **December 14 recheck.** On `c289a4ad34fa9318f128796e5fbffcaa86ec0c5e`
  the isolated Turlo group declarations passed with both the inline
  singleton and the local binding. The script read back the empty
  symbol and `Some("one")` from `Group[String]`. The original query
  suite hits separate HTTP construction and type errors. The reported
  list cast failure needs a reproducing example before a compiler change.
- [ ] Check result inference for escaping generic row decoders. In
  `turlo.Projections.and_select`, an inline lambda using two
  `when { Ok(value) <- ... }` bindings and returning `Ok({first, second})`
  type checked but failed native closure conversion with
  `native_ir.closure_result`. Calling a named generic helper with an explicit
  `Result[{T, U}, Error]` result passed the live PostgreSQL probe.
- [ ] Investigate generic parameter shadowing during native specialization.
  In Turlo's `src/turlo/Keysets.terl`, name the second generic parameter
  `Cursor` throughout instead of `Marker` and run `tests/Keysets.terls`.
  The `Window[Int, String]` consumer failed with
  `native_ir.generic_unification` comparing `turlo.Pagination.Cursor` to
  `String`, even though only the error types were imported from Pagination.
  The same consumer passed with `Marker`. Add a minimal module regression
  for a type parameter sharing a name with a dependency's public type.
  **December 14 reproduction.** The two-module reduction on
  `c289a4ad34fa9318f128796e5fbffcaa86ec0c5e` imports only
  `demo.Pagination.InvalidChunkSize`. Both names pass source checking.
  The generic `window[Int, String](1, "one")` fails native unification
  against `demo.Pagination.Cursor` when the parameter is named `Cursor`.
  Renaming the parameter to `Marker` returns the correct data and cursor.
  Keep the original Keysets test open as well. Its list pattern on
  `first.data` loses the List type in a separate reduced run with `Marker`.
  **December 14 controls.** Both names pass the two-module test on
  `1de7448dc6c020f567e8578badfc04adcf599ab9`. The original Keysets
  script with isolated providers reaches `native_ir.list_pattern_type`
  with either name. Six smaller cases lose the list type when matching
  a projected field. Matching a direct list and reading the field's
  length both work. On `2312f4e8c58bdff0bac4267658ec3192eac2aa93`
  all eight cases and the original script with `Marker` pass, while
  `Cursor` still fails unification.
  **Combined check.** On `445d2cfe59c0e95efdd9eb7f650cf446fc5204a8`
  the unchanged script passed with both spellings of the generic
  parameter in the isolated providers. All eight field controls,
  three focused tests and 559 related tests passed. The nested nominal
  record test still rejects a different instantiation. Repeat in the
  complete Turlo checkout on the release tree.
- [ ] Check recursive forwarding of a fixed callback in native lowering.
  Passing `visit: (Row) -> Result[Bool, Error]` directly into the recursive
  `fetch/6` and `deliver/3` functions in Turlo's `PostgresStreams` reached
  `native_ir.higher_order_recursion` when an inventory script used the
  generated stream consumer. The callback is unchanged across iterations.
  Test reuse of a single specialization for this case.

  **Reasoning Model Chapter 2 follow-up, 2026-12-15.** The original §2.7
  attempt reached `native_ir.higher_order_recursion` in the helper that
  forwards the same token-emission callback through greedy decoding. The
  following standalone reduction now checks and runs on both the 05:41
  workspace compiler (`a7825e18d8aa`) and the 08:40 validation compiler
  (`dd7b307af974`). Run `terlc run EmitTokens.terl` and expect `3`, `2`, and
  `1` on successive lines.

  ```terlan
  module probe.EmitTokens.

  import std.io.Console.{println}.

  emit_tokens(remaining: Int, emit: (Int) -> Unit): Unit ->
      if {
          remaining == 0 -> Unit;
          _ ->
              let _printed = emit(remaining);
              emit_tokens(remaining - 1, emit)
      }.

  pub main(): Unit ->
      emit_tokens(3, ((token) -> println("${token}"))).
  ```

  Keep the application check open. After the parser issue below is fixed,
  run §2.7 with the tokenizer captured by the callback, the real Qwen3
  checkpoint, and both the token-count limit and end-of-sequence cases.

- [ ] Preserve receiver-call lambdas after a binding inside a `case` branch.
  The Reasoning Model Chapter 2 tokenizer example reaches `parse_error` at
  the callback arrow during project interface preparation. On December 15
  the 08:40 validation compiler (SHA-256 prefix `dd7b307af974`) rejects the
  following file under `terlc check CaseCallback.terl`. The 05:41 workspace
  compiler (prefix `a7825e18d8aa`) accepts the same file. The exact diagnostic
  is `error[parse_error]` with `unexpected token` at `->`.

  ```terlan
  module probe.CaseCallback.

  import std.collections.List.
  import std.io.Console.{println}.

  pub show(enabled: Bool, ids: List[Int]): Unit ->
      case enabled {
          true ->
              let _started = println("Tokens");
              ids.each((id) -> println("${id}"));
          false -> Unit
      }.

  pub main(): Unit -> show(true, [1]).
  ```

  In `../terlies/llm_model/chapter_02`, the 05:41 control passed `make test`
  and `make test-inference` with Terlan PyTorch `ddcfb8c`. The checkpoint test
  verifies logits shaped `[1, 6, 151936]` and next token `20286`. The 08:40
  build stops during interface preparation at `Main.terl:32` when running
  `make test`. Verify the unchanged reduction and both package targets on
  the same compiler before resuming the chapter port.

- [ ] Keep receiver resolution local to each imported mapper during native
  specialization. With a public projection on both inventory models and
  calls to both page providers in `VerifyModels.terls`, checking passed.
  Lowering the product collection then inferred a warehouse page for
  `bind(connection, parent).query().fetch(page)` inside
  `storage.run[PageResult[ProductRecord]]`. An explicit private
  `resource_page` return type restored the correct result. Verify both
  model orders and the original inline closure.
- [ ] Report actor resource worker exhaustion before starting an operation
  that cannot finish on the remaining request budget. A PostgreSQL 18
  Turlo seed of 1000 tasks reached the 1024-request worker lifetime while
  decoding returned columns one at a time. The driver reported
  `postgres.indeterminate` on rollback. Sequence state and separate
  connections confirmed that PostgreSQL had assigned 1000 IDs, written
  no events and committed no tasks. Turlo's ordered JSON aggregate avoids
  the per-column worker calls. Preserve isolation and never replay a
  possibly executed mutation. Test diagnostic behavior at the boundary.
- [ ] Preserve receiver-specific result types in generated bulk decoders.
  In `create_many_on`, matching `Ok(count) <- data.length()` for Json and
  comparing `count == rows.length()` for a List in the same guard produced
  `native_ir.operator` with an Int and a managed reference. Separating the
  JSON decoder and passing an integer count compiled. Inline nullable
  branches combining `Ok(None)` and `Ok(Some(item))` in a guard also
  produced `native_ir.cast_check` for a redundant union of success types.

- [ ] Verify forwarding of nested trait arguments and native specialization
  of nullable batch reads. In Turlo, forwarding a provider bounded by
  `BatchRelationship[Provider, Key, Option[Value]]` to `related_many`
  failed to satisfy `BatchRelationship[T0, T1, T2]`. Calling
  `provider.load_batch` directly passed checking. An early return of
  `Ok([None | _key <- keys])` combined with `restore_links(reversed, values, [])`
  then failed native lowering in the inventory consumer. The inferred
  result combined a concrete warehouse record with unresolved `Named(Value)`
  in `native_ir.cast_check`. Exercise both the all-null and mixed-key paths.
  The smaller `turlo/tests/Records.terls` example also showed a silent
  failure with string keys. Inside `optional_many`, inferred calls to
  `present_keys(keys, [])` and `reverse_keys(keys, [])` produced all-null
  output for a mixed list and hid the offline provider error. Explicit
  `present_keys[Key]` and `reverse_keys[Key]` restored both results in the
  reproduction. Compare generated code for inferred and explicit calls.

- [ ] Reduce listener specialization failures in Turlo's generated model.
  An empty generic `NoEvent[Record]` used as `NoEvent[ProductRecord]()`
  failed to satisfy `Created[NoEvent[T0], ProductRecord]`. A local private
  atom and private implementation passed checking but failed native lowering
  of `create_on` at `__receiver__:created` through the imported resource
  factory. The generated concrete public struct and public implementation
  passed the inventory contract test. Verify private implementations used
  from their defining module across imported generic specialization.
- [ ] Preserve the type of a locally constructed private struct captured by
  a transaction closure in a specialized generic route handler. On 2026-12-13
  the Turlo inventory application passed `terlc check .`, then failed native
  lowering of `Product.store` with `native_ir.closure_capture` and
  `row is not a typed lexical value`. The handler constructed
  `let row = NewProduct { #fields: input.fields }` and passed
  `(connection) -> bind(connection, parent).create(row)` to `Session.run`.
  Cover both that local binding and the explicit `row: NewProduct` parameter
  used in the extracted `create_in` method.
- [ ] Reduce two inference failures from the Turlo inventory consumer.
  An inline `case` mapping a nullable description to `Json.encode(item)`
  or `Json.null()` inside an encoded object failed at `native_ir.let_result`.
  Extracting a helper with an explicit `Json` result worked. Separately,
  passing `environment.get("TERLAN_DATABASE_URL")` as the optional URL
  of an imported session constructor reported `Option[Binary]` versus
  `(some, Binary) | none` until the caller imported `std.core.Option`.
  Reproduce both across module boundaries and check native execution.
- [ ] Diagnose native dispatch for a connector stored in a struct field.
  On 2026-12-13 the Turlo inventory script stored `Database.connect_default`
  in a private `(String) -> Result[Pool, Error]` field alongside an optional
  URL. Extracting the field into a local and invoking it for a configured
  URL failed with `native_export_missing`. A separate non-generic pool
  method failed with `native_transition_capacity` even without a mapper.
  The missing-URL branch passed. Passing the same connector as an argument
  at call time passed the live lookup. Add a reduced regression covering
  imported function values and lambdas, including a suspending driver call.
- [x] Add `Int.checked_mul_div` with widened, overflow-safe intermediate
  arithmetic and complete boundary coverage.
- [x] Add atomic bounded file reads that enforce their allocation limit across
  concurrent file replacement.
- [ ] Add bounded, correlated, monitor-aware request/reply through a stable
  supervised service reference across physical process replacement.
- [ ] Fix the TypeScript binding generator panic on a concrete record alias.
  Reproduced on 2026-12-13 with `terlc 0.0.11` built from `a922cede3`
  with local changes (binary SHA-256
  `55c68aac5d0e6794e3c24dc209047147cc19686960f8e4910b2f8eae96e1127d`).
  AngularTS `798b130a7` hits this panic during `make bindings` with
  `AngularElementOptions<T extends object = Record<string, unknown>>`
  specialized as `AngularElementOptionsDefault`.

  Save these declarations as `options.d.ts`. The interface alone generates
  successfully. Adding the alias makes the same command exit 1.

  ```ts
  export interface Options<T extends object> { component: T; }
  export type Fixed = Options<Record<string, unknown>>;
  ```

  ```sh
  terlc bind typescript --input options.d.ts --namespace fixture.sdk --out out
  ```

  `RecordOperation::constraints` in `commands/bind/ts_record_helpers.rs`
  passes a concrete `ObjectLike[Record[Unknown]]` obligation to
  `render_head_generic_bounds` after specialization has removed the last
  generic parameter. The renderer panics at
  `crates/terlan/src/compiler/hir/interface_render.rs:690` with
  `checked callable constraint must have a declaration-head representation`.

  Add a regression test covering both constructors and their generated
  signature tests. Preserve the `ObjectLike[T]` bound for `Options[T]`,
  recognize that the concrete record satisfies it for `Fixed`, and retain
  the evidence in the binding manifest. Verify both generated modules
  typecheck, then run `make bindings bindings-check` and `make check` in
  AngularTS `integrations/terlan` with `TERLC` set to the candidate compiler.
- [x] Expose bounded incremental child output through `std.system.Process` in executable Linux and macOS VM builds. `command.stream(chunk_bytes)` returns an actor-owned handle. The VM pumps both pipes and stdin with a shared byte bound, timeout and one queued block. Read with `next_chunk()` and release with `close()`. The Linux `ProcessTest.terl` suite passed all 18 tests including binary transfer, separate pipes, invalid sizes, stale handles and exit status. `ProcessStreamTest.terl` verified foreign actors cannot consume or close the stream. Turlo exercises sink-driven termination and live HTTP via curl. Interactive port writes and general TCP support are separate work.
- [ ] Normalize branch result types inside suspending generic functions. Turlo Streams.consume returned `Err(Error(...))` from one arm of an if expression and `pump(...)` returning `Result[Int, Error]` from the other. Native lowering built a union with both struct and named error variants and reported `native_ir.collection_value`. An early guard in pump works. Also cover `source.close_output()` from a helper taking both Source and Sink, which remained a receiver call until cleanup moved to a single-trait helper.

- [ ] Support `std.vm.Port.open` in executable Terlan scripts. The 0.0.11
  validation build accepts this `PortOpen.terls` with `terlc check`, but
  `terlc run PortOpen.terls` exits 1 with
  `error[native_ir.unsupported_application_function]` while lowering the
  `open` receiver call in `script.PortOpen.main/0`.

  ```terlan
  import std.core.Result.{Err, Ok}.
  import std.vm.Port.

  case Port.command("/bin/true", [], []).open() {
      Ok(_) -> true;
      Err(_) -> false
  }.
  ```

  Acceptance: run a script that asserts a fixture process starts, closes the
  returned port, and verifies the child has stopped. This would let Turlo's
  HTTP test script own its service lifecycle, which its Makefile handles today.
- [ ] Admit the full HTTP lifecycle middleware contract for source routers.
  On 2026-12-14 this minimal application passed
  `terlc check .` but `terlc build .` failed with `error[serve.aot.router]:
  lifecycle admission is not implemented for source routers`. Removing
  only `.lifecycle(observe)` made the build pass.

  ```terlan
  module probe.Http.
  import std.http.{Request, Response, Router}.
  import std.http.Router.{LifecycleAllow, LifecycleDecision, LifecycleEvent}.

  observe(_event: LifecycleEvent): LifecycleDecision -> LifecycleAllow.
  health(_request: Request): Response -> Response.text("ok").
  pub router(): Router -> Router().get("/health", health).lifecycle(observe).
  ```

  The rejection is in `std/http/native/src/source_descriptor/router.rs`.
  The existing `shutdown_handoff` can report active handlers. Keep its
  semantics distinct from completion of generation shutdown.
- [x] Expose completed generation shutdown with `Router.on_shutdown`.
  On 2026-12-14 a standalone application appended one marker on TERM.
  Turlo's `make test-application-shutdown` held a request across a source
  reload and another across TERM. Both generations ran two configured
  hooks once in reverse order after their final handler. Offline inspection
  produced no markers. The compiler daemon now receives the first change
  batch after acknowledging startup. All 527 HTTP package tests passed.
- [ ] Preserve callable types during generic closure lowering. In
  `turlo.Scopes.handler[Local]`, returning the imported `std.http.Router.Handler`
  alias made `terlc run tests/Scopes.terls` reject the lambda with
  `native_ir.expression` and checked type `unknown`. Spelling its result
  as `(Request) -> Response` passed the same test. In `turlo.Application.router`,
  capturing local bindings for `app.#hooks` and `app.services` directly
  in the shutdown closure passed checking but failed `terlc build` with
  `native_ir.closure_capture` for `hooks`. The equivalent typed helper
  `mount_shutdown[S]` compiled and passed the live lifecycle test.
  In Turlo's generated console, a generic `Deployment.postgres[C,S]`
  registering `(_services: S, input: Input) -> check(connect, input)`
  passed checking but failed native execution with
  `scripts.Console.turlo.Deployment.check/2 has no function in native application closure`.
  A named concrete handler calling the exported check passed against PostgreSQL.
  In `turlo.JsonRules`, extracting a generic reader from a rule into
  `let decode = rule.#decode` before creating a list closure, then passing
  `decode` to a generic helper inside it, failed native execution with
  `native_ir.function_value_target` for `decode/2`. Capturing two such
  readers and invoking them directly inside `combine` instead produced
  `native_ir.closure_capture` for `left`. Cover both variants in the
  generic closure tests.
- [ ] Normalize imported primitive identities in generic trait results.
  Importing `Int` from `std.core` in `turlo.Parameters` and using
  `Int.from_string` passed checking but failed `terlc run tests/Parameters.terls`
  with `native_ir.collection_value`. Specializing a codec returning an
  integer expected a managed `Named(std.core.Int)` inside `Ok` and
  `Ok(Some(...))` but received a primitive integer. Calling
  `std.core.Int.from_string` without importing the module passed both cases.
  Also cover `TextParameter.parameter_schema()` on an imported unit type.
  In the generated Warehouse model the checker resolved this to a missing
  module function. Binding the receiver to a local first passed.
- [x] Preserve concrete generic receiver identity through field projection,
  chained receivers, imported trait results, and applied generic records.
- [x] Infer the result of `case` expressions during native generic specialization.
  Mario's calendar JSON passed checking but failed `Json.put/3` specialization
  because its case-bound local had no inferred type. Case inference now binds
  pattern payloads in isolated branch scopes and requires a shared result type.
  Verified 52 generic-specialization tests, both branches of the isolated JSON
  reproduction, and the three-row backtest publishing and verifying all six
  artifacts. Full-history replay remains a separate application gate.
- [ ] Preserve the type argument of a generic struct through a script-local
  binding when its stored fields do not mention the type parameter. In the
  Turlo success-contract prototype, a factory returned `JsonSuccess[CreatedBody]`
  with `status: Int` and `description: String` fields. After
  `let success = created_success()`, invoking its generic `document` receiver
  passed checking but failed native specialization with
  `native_ir.generic_unification` (applied type versus expanded struct).
  Verify the bound and directly chained calls produce the same JSON.
  Turlo's generated `ProductColumn[T]` also reproduced this with only a
  private String source. An empty `List[T]` field retains the specialization.
- [ ] Preserve a concrete closure signature when a generic receiver calls a
  non-generic helper. In Turlo's generated `ProductColumn[T].in_set`,
  `operand((plan: Conditions) -> subquery(plan, field.#source, " IN ", source.statement(plan.params)))`
  passed checking but failed native compilation with
  `native_ir.closure_signature` for `inventory.Product.operand/1`.
  Compare with the working non-generic `subquery_filter` helper in
  `turlo/templates/model/Mapper.terl.in` and verify both execute the same query.
- [ ] Verify native specialization of a stored callback in a chained generic
  receiver. In Turlo's `Eager.terl`, the signature
  `(first: RelationshipPath[Scope, Root, Via]) then[Value](next: RelationshipPath[Scope, Via, Value])`
  returned `RelationshipPath[Scope, Root, Node[Via, Value]]`. Both a filtered
  and an unfiltered `Reservation.product_path().then(Product.warehouse_path())`
  passed checking and failed native specialization of argument one with
  `native_ir.generic_unification` (expanded struct versus applied type).
  Compare with the working `through[U]` receiver in `VerifyPaths.terls`.
  Isolate the receiver name and generic parameter names independently.
- [ ] Preserve the concrete list element type when lowering overloaded
  receiver calls with record keys. In Turlo's generated inventory model,
  renaming `ProductRelationsQuery.load_for_warehouse(keys)` to
  `for_warehouse(keys)` alongside `ProductMapper.for_warehouse(keys, matching = [])`
  passed checking but `VerifyRelations.terls` failed with
  `native_ir.overload_no_match` for `ProductRelationsQuery,List(Map())`.
  Verify both empty and populated key lists on both receivers.
  **December 14 reproduction.** A two-receiver test on tree
  `a1a07395522ec886aaca02520e5e6a75d5fd3f16` reproduced the empty
  record type for populated lists. Renaming the second method exposed
  a separate `native_ir.typed_let_type` failure for the first local key.
  Retaining field types on tree `a8df8d43eeb017115fd03aee74858315e84637be`
  passed the compiler tests and the ordered native case. Reversing the
  fields of a local key still failed with `native_ir.collection_value`.
  Check projected values as well as lengths in the native tests.
  **December 14 candidate.** Tree `8c6498c0af5aad3729430225f5870b9260e3ef3b`
  propagates a list consumer's checked element layout back to the local
  keys. It preserves field evaluation order. The 43 overload tests and
  the broader 262-test suite passed. Cold and warm native runs covered
  empty lists, ordered keys, mixed field order, reversed fields, a
  distinct method name and an invalid integer tenant. A second test
  checked both fields of both keys by name in both receivers. Repeat
  against the generated inventory app with the original query assertions.
  **December 14 live PostgreSQL check.** On combined development tree
  `2312f4e8c58bdff0bac4267658ec3192eac2aa93` with the libpq VM, the
  original inventory script passed in 153.14 s. Changing the method
  declaration and four uses to `for_warehouse` passed in 160.33 s.
  Adding an empty-key call on the mapper passed in 189.24 s. All three
  verified nested loads, duplicate keys, inverse groups and counts.
  The older compiler stopped at HTTP receiver checking before the query,
  so that run cannot establish an overload regression. Repeat on the
  release tree with the same PostgreSQL feature set.
- [ ] Resolve a bound callback before imported receiver methods in native
  lowering. In Turlo's `Joins.pair`, `let read = target.#read` followed by
  `read(row, "")` passed checking but caused `native_ir.import_abi` to report
  conflicting `Pagination.read/2` and `Projections.read/2`. Compare with
  the same call using a local named `decode_target` in `VerifyJoins.terls`.
- [ ] Infer the local record used before a generic callback in Turlo's
  `Target.link`. Inlining the `join_step` body into that receiver and binding
  the resulting record to `step` passed checking but failed native lowering
  with `native_ir.control_prefix` in `VerifyJoinGroups.terls`. Compare the
  inline expression with the typed helper for repeated warehouse targets.
- [ ] Preserve a generic result payload through an imported trait method and
  its native specialization when the payload retains concrete state in its
  fields. Mario's source-declared boundary-cadence strategy implements a trait
  method returning
  `Result[SessionFinalization[BoundaryCadenceProbeState], ProbeFailure]` and
  passes source checking, but native lowering compares
  `Apply(SessionFinalization; Named(FsmState))` with bare
  `Named(SessionFinalization)` and fails with
  `native_ir.generic_unification`. Add a domain-neutral provider/consumer
  regression whose imported trait returns a generic product containing its
  state parameter, then cover direct invocation, invocation through an
  imported generic driver, source checking, and native execution. Reproduced
  with compiler artifact
  `26c6a0c01f6d8bfbe7aa3e2cabff8832cca40cb56b9c0a066b46d21881fab160`
  after 210.87 seconds at 1,654,188 KiB peak RSS. Evidence is retained at
  `target/roadmap-0.0.11-mario/boundary-cadence-probe-generic-finalization.log`.
  A constructor-only reduction excludes the backtest driver and reproduces the
  same mismatch on rebuilt compiler artifact
  `9ba5b89c03ce729c1b1cd51d286a9e61c40bf7f13e064e4bbf54b21555749cc5`
  in 10.85 seconds at 250,216 KiB peak RSS. Reduced evidence is retained at
  `target/roadmap-0.0.11-mario/generic-session-finalization-reduced.log`; Mario
  exposes it as `make reproduce-native-generic-session-finalization`.
  Reconfirmed independently of the Unit setup failure on candidate
  `88a6011f` (2026-12-13). From Mario run
  `make reproduce-native-generic-session-finalization TERLC=$PWD/target/goal-continuation-2026-12-13/receiver-opaque-candidate/toolchain/terlc`.
  The same test root passes `terlc check`, but native compilation fails
  in 5.86 s at 207,116 KiB RSS: `Apply(SessionFinalization;Named(FsmState))`
  does not match bare `Named(SessionFinalization)`. No session opening or
  Unit argument occurs in this reduction. The production strategy returns
  this parameterized result at `SessionCloseMovingAverageStrategy.terl:172`
  and constructs it at line 210. Verify this case separately: the first
  integrated SPY diagnostic is still the Unit setup mismatch below.
  Logs: `mario/target/goal-continuation-2026-12-13/candidate-window-88a6011f/spy-run-vofSDs/{finalization-check,reproduce-native-generic-session-finalization}.log`.
  **Nested result receiver, 2026-12-13, candidate `a844a7d2`:** Both isolated
  generic controls and BoundaryMinuteExecutionCadenceTest now pass. The next
  gate, BoundaryCadenceProbeTest, fails with `native_ir.generic_unification`.
  In Mario's SessionBacktestDriver.terl:297 the outer `Ok(finalization)`
  binds a SessionFinalization; the inner `Ok(run_state)` binds BacktestRunState.
  Specializing `SessionFinalization.current_state/1` from `Var(finalization)`
  reports BacktestRunState as its receiver. Test distinct nested success
  bindings with the outer receiver and inner value used in one constructor.
  Reproduce from validation/boundary-session-moving-average with
  `terlc test tests/validation_boundary_session/BoundaryCadenceProbeTest.terl --coverage-source src/validation_boundary_session/BoundaryCadenceProbe.terl --coverage-threshold 100`.
  Evidence: `mario/target/goal-continuation-2026-12-13/receiver-unit-candidate/`
  (controls.log, build.log, probe.trace.gz, snapshot.sha256).
  Candidate `3b0fbace` also failed the same coverage probe on 2026-12-13
  (`/tmp/spy-probe3.log`, PID 18263): `Var(finalization)` still supplied
  BacktestRunState to SessionFinalization.current_state/1. The direct
  provider check below independently still failed on this binary.
  The qualified trait fix in `b9905cbb3` passes the reduced receiver test.
  The corresponding SPY probe progressed to `native_ir.cast_check` inside
  `SessionBacktestDriver.close/4`. Its enclosing `call_profile_missing`
  reports the consequence of a failed lowering. A receiver projection left
  the provider's `FsmState` in the cast of the following constructor result.
  See `receiver-owner-candidate/probe.log` under the same evidence root.
  With bare unbound projections deferred, `projected-state-candidate/probe.log`
  records the four-session native test passing with 5/5 declarations covered.
  The reduced call and constructor case also passes (2/2). The preceding
  `singleton-literal-candidate/fsm-before.log` reproduces the cast failure
  independently of the suspension profile diagnostic.
- [ ] Profile native test latency on Mario's independent portfolio valuation
  regression (2026-12-13, release candidate `86c0b7685`). From Mario, run
  `make session-replay-valuation-test` with that prebuilt compiler. One
  four-session fixture took over 15 minutes to reach native emission and
  exceeded 4 GiB RSS during a concurrent SPY build. The test ultimately
  passed with 2/2 declarations covered. Separate compile, link, coverage
  and execution costs on an isolated rerun before attributing the delay.
  Result: `mario/target/goal-continuation-2026-12-13/equity-bY6rgp/test.log`.
  Second workload on the same release: `make adaptive-driver-test` with
  prebuilt toolchain and declaration coverage. Before the test summary,
  terlc alone reached 25m49s elapsed, 31m29s CPU, 4,263,380 KiB resident
  (live sample, not a completion time). The machine experienced heavy
  concurrent memory pressure; repeat serially before interpreting timings
  as a compiler regression. See `equity-jljPJE/compiler-sample` and
  `equity-jljPJE/test.log` under the same evidence root.
  The workload subsequently passed all ten tests with 194/194 declarations
  covered. This is a compilation-cost observation, not a correctness failure.
- [x] Track the SPY moving-average **consumer migration** for receiver
  ownership separately from the native specialization issue. On candidate
  `a844a7d2` (2026-12-13), in Mario's `packages/trading-model-moving-average`,
  `terlc check src/trading/model/moving_average/MovingAverageState.terl`
  rejects private methods `established_continuity_failure` (196) and
  `ordered_continuity_failure` (217): their receiver `PriceObservation[Basis]`
  is defined in PriceObservation.terl, not MovingAverageState.terl.
  From `validation/boundary-session-moving-average`, `terlc check
  tests/validation_boundary_session/BoundarySessionMovingAverageTest.terl`
  exits 0, but `terlc test` on that file with
  `--coverage-source src/validation_boundary_session/SpyExecutionAdmission.terl
  --coverage-threshold 100` rejects both declarations before execution.
  A consumer check alone is not evidence that the dependency bodies pass.
  Verify provider ownership and both native strategy tests after migration;
  this diagnostic does not establish a compiler defect. Logs:
  `mario/target/goal-continuation-2026-12-13/production-a844a7d2-gA4QcX/`.
  After the two helpers became module-private functions and the owning
  state gained the causal check, the direct provider check passed. Native
  execution then exposed a separate inference failure in `observe/3`.
  The model and state carried the session basis literal while the successful
  input payload widened it to `Atom`. See `receiver-owner-candidate/strategy.trace`
  and the reduced test in `tests/language/basis`. Both strategy tests
  subsequently passed with 2/2 declarations covered in
  `projected-state-candidate/build.log`. That build then reported six
  misplaced private receivers in SessionCloseMovingAverageBacktestApplication.
  They were converted to private functions with explicit spec arguments.
  Runner admission remains a separate gate.
- [ ] Normalize the standard `Unit` value and nominal type while specializing
  an imported generic receiver whose setup type is inferred from trait
  evidence. A direct Unit-setup receiver and the equivalent five-argument
  receiver both execute natively. Adding the production inference order--one
  trait first returns `State`, then a second trait consumes `Setup`--makes
  native lowering reject `AtomLiteral(unit)` versus `Named(Unit)` while
  specializing the setup argument. Source formatting, lint, and checking all
  pass. Preserve one canonical concrete Unit type through trait-bound
  inference, imported receiver selection, explicit and inferred generic
  arguments, Core IR, native specialization, and result lowering. The reduced
  provider/consumer regression fails in 7.37 seconds at 168,656 KiB peak RSS
  with compiler artifact
  `9ba5b89c03ce729c1b1cd51d286a9e61c40bf7f13e064e4bbf54b21555749cc5`.
  The production partial-session replay reaches the same defect before any
  finalization after 167.39 seconds at 1,577,052 KiB peak RSS. Evidence is
  retained at
  `target/roadmap-0.0.11-mario/generic-unit-setup-initialization.log` and
  `target/roadmap-0.0.11-mario/boundary-minute-unit-specialization.log`; Mario
  exposes the passing controls as `make validate-generic-unit-setup-control`
  and the reduction as `make reproduce-native-generic-unit-setup`. Rebuilt
  compiler artifact
  `356fb598aebe7b08d8c26fea0170434bd5d463122eb246ca27835f6c0b697bce`
  still fails the reduction in 6.26 seconds at 161,200 KiB peak RSS while both
  direct-state controls pass in 6.29 seconds at 170,616 KiB. Current evidence
  is retained at
  `target/roadmap-0.0.11-mario/generic-unit-setup-latest.log` and
  `target/roadmap-0.0.11-mario/generic-unit-setup-control.log`.
  **SPY gate, 2026-12-13, candidate 88a6011f:** after the opaque
  constructor and recursive reader tests passed, the integrated build
  stopped at `BoundaryMinuteExecutionCadenceTest.terl:112` before replay.
  Native specialization of argument 3 of
  `trading.backtest.session.SessionBacktestDriver.start/5` reports
  `native_ir.generic_unification`: `SessionSetup` inferred as both
  `AtomLiteral(unit)` and `Named(Unit)` from `Atom(Unit)`. Both the probe
  and the actual session-close moving-average strategy declare Unit setup.
  With the same pinned compiler, VM and worker, the two direct controls
  passed in 4.49 s; the reduced `start_with_context/6` failed at argument
  4 in 4.20 s, independent of Polars or the SPY input. Reproduce in Mario
  with `make validate-generic-unit-setup-control reproduce-native-generic-unit-setup TERLC=$PWD/target/goal-continuation-2026-12-13/receiver-opaque-candidate/toolchain/terlc`.
  Require both the reduced case and the original minute cadence test to
  execute. Evidence: `mario/target/goal-continuation-2026-12-13/candidate-window-88a6011f/spy-run-vofSDs/`
  (`log`, `resources.txt`, `validate-generic-unit-setup-control.log`,
  `reproduce-native-generic-unit-setup.log`). The 12:04.27 elapsed time
  and 2,520,736 KiB peak RSS cover all preceding gates, not just this test.
- [x] Reuse the HTML parser’s void element rules in native and JavaScript
  template rendering. Five Terlan template tests, two JS renderer tests and
  Turlo’s layout check passed with no closing tags for `<br>` or `<meta>`.
- [ ] Resolve generic arity against the imported type's module. In the Turlo
  inventory app, defining `turlo.PostgresJobs.Projection[T]` caused uses of
  `turlo.Projections.Projection[ProductField, K]` in Product.terl to fail
  with "expects 1 type argument(s), found 2". Product explicitly imports
  the two-argument type and never imports PostgresJobs. Renaming the queue
  adapter to QueuedEvent removed the error. Test two modules exporting
  the same short name with different arities in both source orders.
  A second reproduction in Turlo uses a zero-argument record alias. Rename
  `turlo.Scheduling.ScheduleRule` to `Rule` throughout Scheduling.terl and run
  `make test-schedule`. The unit tests pass but the tasks CLI rejects
  `turlo.Requests.json[T](rule: Rule[T])` with "expects 0 type argument(s),
  found 1". The generated orders app in `make test-scheduler-db` also fails.
- [ ] Preserve declared union identity when storing a case result in a record.
  In Turlo's PostgresWorkflows.terl, inline the case from decode_step as
  `let result = case state { "done" -> StepDone(output); "retry" -> StepRetry(retry); _ -> StepFailed }`
  in step_info, using the original three-member StepResult union. The orders
  fixture passes type checking but native compilation of StepInfo reports
  `native_ir.collection_value` with different managed reference IDs. The same
  mismatch occurs storing a case over waiting, sleeping, completed and
  cancelled directly in Run.state. Cover both with `make test-journal-db`.
- [ ] Resolve typed template calls in native overload selection. In the Turlo
  middleware example, `Response.html(Greeting(title = "Welcome", name = name))`
  failed with `native_ir.overload_no_match` for `Named(Greeting),Int`.
  Returning the template from `page(name: String): Template.Html` first
  selected the typed overload. A nested `Layout(content = Greeting(...))`
  also fails with `native_ir.constructor` for `Greeting/2`. Cover both
  positions when resolving template calls.
- [ ] Preserve named functions used in struct fields after a fallible call
  during native continuation lowering. In Turlo's accounts fixture,
  `Flows(seconds = 600, accepts = acceptable)` after
  `PostgresAccounts.accounts(...)` passed checking but failed during
  `members.Http.configure_router/1` export. The compiler reported
  `native_ir.call_capture` for the unavailable scalar `acceptable`.
  Inlining the lambda into the implicit constructor also failed with
  `native_ir.unsupported_application_function` at `ConstructorCall(Flows)`.
  An explicit Flows constructor accepts the same callback in the route test.
- [ ] Widen a locally inferred `Some(String)` to `Option[String]` before
  lowering equality. In Turlo's account route test, binding
  `let unavailable = Some(expected)` then comparing
  `response.body_text() == unavailable` passed checking but failed
  `native_ir.operator` with distinct managed references. Comparing to
  `Some(expected)` directly worked.
  A reduced December 14 probe on tree
  `d5f69b4479f2ec64cc8b6efeddda3d7c597b61d0` passed checking but failed
  earlier in native lowering with `native_ir.typed_let_type`. The checker
  retained `(some, Binary)` for the local and the union with `none` for
  the other operand. Both orders of equality and a local inequality failed.
  An inline constructor and a helper returning Option both passed.
  Require successful execution for equal, unequal and absent values and a
  source diagnostic for an incompatible payload.
- [ ] Pass the expected HTTP handler type into module member overload resolution.
  A generated Turlo account app failed checking at
  `web.router().get("/session", Browser.challenge)` with an ambiguous
  function value after adding the Web receiver method of the same name.
  An explicit `(request: Request) -> web.challenge(request)` works. Cover
  both the plain one-argument handler and the two-argument receiver form.
- [ ] Align native union injection with type checking for nested error aliases.
  Turlo's `Links.target` passed checking with `LinkError = UrlError | InvalidKey | InvalidExpiry`.
  Returning `Err(InvalidPattern(...))` failed with `native_ir.union_member`
  because the native result retained `UrlError` as a nested union. Test
  construction and matching through both aliases. Turlo currently wraps
  the route error in `RouteFailure` to preserve its details.
- [ ] Specialize nested function types in generic struct fields during native
  lowering. In Turlo's reports fixture, a `Reply[T]` field containing
  `Option[(T) -> String]` passed type checking. Constructing `Some(select)`
  retained the generic T inside the cast while the field expected the
  concrete summary record. A `List[(T) -> String]` initialized with `[]`
  produced the same `native_ir.collection_value` mismatch during export.
- [ ] Resolve overloaded JSON receiver calls inside generic render callbacks.
  In Turlo's tasks OpenAPI export, passing
  `(value: T) -> Response().with_status(status).json(encode(value))`
  to `Responses.make` specialized the counted page renderer as
  `Result[Json, Error]` instead of `Response` and failed with
  `native_ir.generic_unification`. The small response test passed with the
  same source. A `render_json(status: Int, body: Json): Response` helper
  allowed both consumers to run.
- [ ] Infer a JSON result for a list match in a generic receiver. In
  `turlo.Requests.describe`, binding the result of
  `case contract.#schemas { [one] -> one; many -> Json.encode({allOf: many}) }`
  passed checking but failed with `native_ir.let_result` for the suspending
  binding `schema`. The typed `body_schema(List[Json]): Json` helper works.
- [ ] Resolve `Bytes.from_list([...]).concat(other_bytes)` in native lowering.
  The Turlo upload fixture hit `native_ir.unsupported_application_function`
  for `__receiver__:concat`. Explicit `Bytes.concat(left, right)` works.
- [ ] Verify native invocation of a zero-argument schema callback stored in a
  generic success descriptor. The four-route Turlo exporter passed checking
  but exited with `native_status` (unknown status 1887782602) when it called
  the stored function. Passing the same schema directly at export succeeded.
  A one-argument callback also failed in Turlo's scalar projection test.
  Storing a named `Subqueries.read_string` reference directly in
  `WarehouseColumn[String].#read` and invoking it through `ValueSet`
  reached the first `select_with` in `VerifySubqueries.terls` and exited
  with unknown status 1216505578. Passing `(row: Row) -> row.string("__scalar")`
  through `mapped_column[String]` instead passed the PostgreSQL checks.
  Compare both paths with the same typed result and captured error cases.
- [x] Preserve declared struct field types and nominal coverage in union patterns.
  Turlo pagination uses `InvalidPage { field: String } | InvalidPaginationConfiguration`.
  Matching `InvalidPage { field: field }` previously lost its field type as
  `Dynamic` and was incorrectly reported non-exhaustive. Binding now uses declared
  field types, including generic substitutions and unions of matching payloads.
  Coverage normalizes pattern identities through the same alias environment as
  the variants, handling both standalone modules and loaded project interfaces.
  The single-module semantic export was exhaustive and the project export was
  not; `target/goal-turlo/pagination-record-debug.log` captures the identity mismatch.
  Native generic specialization now selects matching nominal variants and binds
  their declared fields; this fixes `native_ir.generic_argument` from JSON records
  containing an unresolved `Var(field)`. Verified local/imported identity, generic
  fields, rejected unknown fields, conservative literal/guard coverage, visibility,
  and an executable generic-consumer regression: 63 pattern, 53 field/import,
  and 56 native specialization checks pass. The rebuilt compiler also passes
  Turlo's strict pagination script, including routed JSON errors. Evidence under
  `target/goal-turlo/`: `pagination-pattern-regressions.log`,
  `pagination-visibility-regressions.log`, `pagination-native-regressions.log`,
  and `pagination-framework-regressions.log`.
- [x] Encode literal record lists without an explicitly widened row helper.
  JSON evidence now checks every union member recursively and rejects unsupported
  members and recursive aliases. Native specialization retains mixed-list types,
  anonymous record layouts, and function-local collection witnesses. Generic
  integer widening extends through lists, unions, and writable record fields,
  allowing literal-row concatenation while preserving readonly singleton fields,
  atom tags, and unchanged union ordering. Collection inventory errors now identify
  the affected function. Turlo's `tests/JsonValues.terls` verifies encoding,
  builder mutation, responses, nested and mixed values, concatenation, local page
  construction, and both branches of union-returning functions. The served
  pagination fixture uses literal rows again; the typed-row workaround is removed.
  Verified 208 expression/trait/receiver checks, 26 JSON/boundary checks (including
  three repeated JSON checks), two union-substitution checks, and 110 native
  collection/specialization checks. JSON, pagination, application-client, and full
  PostgreSQL integration runs pass, including migrations, HTTP writes/listing,
  rollback, and routed reads. Evidence under `target/goal-turlo/`:
  `json-union-widening-regressions.log`, `json-union-widening-final.log`,
  `json-union-substitution.log`, `json-union-collection-final.log`,
  `json-union-all-values.log`, and `json-union-postgres-verified.log`.
- [x] Resume protocol-owned HTTP handlers waiting for actor replies through
  the VM mailbox. Turlo's calculation route previously failed with
  `serve.aot.http_io` on an Int receive. The TLS regression receives two
  delayed replies and checks that a missing third reply times out with 504.
  Eleven targeted runtime tests passed, including HTTP/2 reset isolation,
  channel admission and detached actor lifetimes. See `target/goal-turlo/work-mailbox.log`
  and `work-actor-final.log`.
- [ ] Check contextual typing of a local actor message passed to
  `Message.wrap[Calculation](task)`. The middleware example's
  `let task = {reply: Process.current[Int](), delay: delay, job: job}`
  with `type Calculation = {reply: Process[Int], delay: Int, job: Job[Int]}`
  passed checking but failed native application admission. The diagnostic
  identified a map containing the process intrinsic. A named struct worked
  in the served example. Compare a literal passed directly to the wrapper. See
  `target/goal-turlo/work-actor2.log`.
- [ ] Preserve the concrete list element when a generic receiver filters
  process handles directly into a struct field. In Turlo's `Room[T].unsubscribe`,
  inline `[peer | peer <- room.#members, peer != member]` as the value of
  `#members` and run `terlc test tests/ServicesTest.terl` in Turlo.
  Native lowering retains a cast of the resumed call result to
  `List[Process[T]]` while constructing `Room[Int]`. The same comprehension
  bound to `remaining` first passes. See `target/goal-turlo/services-room.log`
  and `services-binding.log`.
- [ ] Check callback fields in implicit struct construction. The tasks cursor
  prototype built `ReadTasks(counted = counted, seek = seek)` from two named
  functions. A script entry point reported an unavailable continuation capture
  for `seek`, and a helper reported missing native type information for
  `counted`. The real provider used two closures over the URL and failed
  native application admission. Reduce these separately before attributing
  them to one cause. An explicit constructor accepted the named callbacks
  (`cursor-constructor.log`). The application now uses a `ReadTasks` trait,
  verified with both injected and PostgreSQL readers (`cursor-trait.log`
  and `cursor-live.log`). See `cursor-listing3.log`, `cursor-fake.log` and
  `cursor-api.log` under `target/goal-turlo/`.
- [x] Resolve a local alias for an imported generic struct consistently in
  trait implementation parameters. The task listing script rejected
  `TaskQuery` as the second parameter of `QueryProvider.fetch_page` but accepted
  its expansion `Query[String, TitleContains, TaskOrder]`. The direct Turlo
  query test accepted a similar alias with primitive predicates. Conformance
  now qualifies local nominal types after expanding transparent aliases.
  The regression accepts primary and secondary local struct names and rejects
  a different module's same-named struct. All 191 selected compiler tests
  passed. The rebuilt compiler ran the reduced consumer and the original
  listing and live PostgreSQL scripts with `TaskQuery` restored. Evidence
  under `target/goal-turlo/` includes `query-alias-native.log`,
  `query-alias-tests-final.log`, `query-alias-fixed.log`,
  `queries-listing-final.log` and `queries-live-final.log`.
- [x] Preserve the checked type of a record literal prepended to a list in a
  recursive call after row decoding. Turlo's activity loader passed checking
  but failed native lowering at `group_rows(rest, position, [{event_id: id,
  kind: kind} | current], completed)` with an unknown lexical type. See
  `target/goal-turlo/batch-related-postgres.log`. The application shares a
  typed row decoder across both paths. Collection specialization now retains
  the checked element type on record literals in list heads. The reduced
  native regression failed before the fix and all 73 selected checks passed
  afterward. The rebuilt compiler ran the standalone inline form successfully.
  See `GroupLiteral.terls`, `group-literal-baseline.log`, `group-literal-native.log`,
  and `group-literal-fixed.log` under `target/goal-turlo/`.
- [x] Keep the managed identity of a list returned through an inferred trait
  output consistent with its concrete implementation. Turlo's
  `record.related(Events(...))` type-checked but native lowering compared
  `Apply(std.collections.List;String)` with `List(String)` inside a Result.
  The reported semantic IDs match the hashes of those two contracts.
  Native identity normalization now treats the qualified standard List like
  a Core list even inside a Result. All 40 selected native tests and Turlo's
  original record, factory, and JSON scripts pass. See `related-direct.log`,
  `related-native.log`, and `related-offline.log` under `target/goal-turlo/`.
- [x] Preserve named tuple field types during native list pattern matching.
  The task seed verifier type-checked but failed native lowering at
  `case tasks.data { [first, second, third] -> ... }` after reading a page.
  A standalone page-returning function reproduces the failure without storage:
  `target/goal-turlo/SeedListPattern.terls` and `seed-list-pattern.log`.
  Structured-pattern type recovery handled struct fields but dropped named
  tuple fields. It now reuses the shared named-field lookup. The reduced native
  regression failed before the fix and passes afterward, together with all
  77 selected pattern and collection tests (`seed-list-pattern-regression.log`
  and `seed-list-pattern-native-final.log`). The rebuilt tools execute the
  standalone reduction successfully (`seed-list-pattern-fixed.log`). The full
  Turlo PostgreSQL suite now passes migrations, served HTTP, pagination,
  immutable records, seed CLI persistence, outbox writes, and whole-batch
  rollback (`seeds-postgres-final.log` under `target/goal-turlo/`).
- [x] Infer factory output types from a provider's visible conformance in imported
  receiver calls. Turlo's `FactoryBatch.make(factory)` previously failed receiver selection
  for `ValueFactory[Names, String]`, while `.make[Names, String](factory)` checks.
  The factory module itself checks, so the failing boundary is caller inference.
  Preserve unambiguous output inference without requiring duplicate type arguments;
  ambiguous implementations must remain rejected. Evidence:
  `target/goal-turlo/factories-direct.log`, `factories-framework-check.log`, and
  `factory-inference-explicit.log`. Implementation evidence is now indexed by
  canonical dispatch identity as well as local trait spelling, without empty
  declaration entries hiding visible implementations. The imported receiver
  regression covers inferred output and rejects ambiguous implementations.
  All 190 selected trait, receiver, and import tests pass, and the rebuilt
  compiler executes factory construction and persistence with inferred types.
  Verification: `factory-inference-regressions.log` and
  `factories-direct-final.log` under `target/goal-turlo/`.
- [x] Compare the actual atom payload when matching singleton errors in a boxed
  union containing struct errors. `Result[Int, Missing | Conflict | Invalid | Error]`
  previously matched `Err(Conflict)` as `Err(Missing)`, returning 404 instead of
  409 in Turlo's resource endpoint. The standalone reduction
  `target/goal-turlo/ResourceErrorPattern.terls` originally printed 404; evidence is in
  `resource-error-pattern.log` and `task-resource-offline-trace.log` in that
  directory. Boxed unions share one physical Atom variant, so matching requires
  both its layout discriminator and the stored atom value. Native matching now
  checks the layout before projecting and comparing that value. All 66 focused
  native pattern checks pass, including success, every singleton error, and a
  struct error. The rebuilt compiler makes the reduction print 409 and passes
  injected resource handlers, shared OpenAPI contracts, all three HTTP
  configuration cases, and the full PostgreSQL suite. Served HTTP and in-process
  requests verify successful edits, conflict responses, and project isolation.
  Evidence under `target/goal-turlo/`: `resource-pattern-native-final.log`,
  `resource-error-pattern-fixed.log`, `task-resource-offline-verified.log`,
  `task-resource-http-configuration.log`, and `task-resource-postgres-final.log`.
- [x] Preserve the selected trait method's return type when an unrelated helper
  has the same short name and arity. Turlo's task resource initially named its
  provider operation `rename`; native lowering assigned that selected trait call
  the nested transaction-result type of private `tasks.Records.rename`, then
  rejected the managed-reference cast. Renaming the provider operation to
  `update_task` initially avoided that diagnostic; the original `rename` spelling
  is now restored and verified. Original evidence: `target/goal-turlo/task-resource-offline.log`;
  the provider and injected implementation are in `tasks/Resource.terl` and
  `scripts/CheckResource.terls`. The reduced native regression now reproduces
  the same cast failure with a generic trait call returning `Result[Int, Failure]`
  beside a private helper returning `Result[Result[Int, Failure], Failure]`.
  Collection signature lookup was dropping an unresolved qualified owner and
  borrowing the unique short-name result. The fix preserves qualified identity
  and leaves unresolved trait calls for later specialization. All 105 selected
  collection, generic-specialization, and receiver-filter tests pass, including
  the reduced native regression and qualified-lookup controls. Rebuilt compiler
  and runtime binaries pass Turlo's injected write/list/resource clients, OpenAPI
  contracts, and the complete PostgreSQL migration, served HTTP, transaction,
  pagination, and routed record-update suite with both `rename` functions present.
  Evidence under `target/goal-turlo/`: `trait-name-nested-regression.log` (before),
  `trait-name-native-final.log`, `trait-name-turlo-offline.log`, and
  `trait-name-turlo-postgres.log` (verified).
- [x] Parse nested callbacks following binding continuations in clause bodies.
  Counted task reads exposed grammar projection treating a `when` continuation's
  semicolon as a new clause, then mistaking the callback for a grouped pattern.
  Projection now tracks separators owned by `let`, bare refutable bindings, and
  `when`, including bindings nested in other bindings. This follows the existing
  EBNF without changing syntax. The original `CountedReadNested.terl` reduction
  passes with the rebuilt compiler. Verified 35 lexer checks, 49 full grammar
  checks, and 58 native specialization checks, including execution of captured
  success values and both failure paths. Turlo's counted-pagination, write/read
  clients, and OpenAPI/validation contracts pass. Evidence under
  `target/goal-turlo/`: `nested-callback-parser-final.log`,
  `nested-callback-native.log`, and `nested-callback-turlo.log`.
  The original failure remains in `counted-pagination-nested-callback.log`.
- [x] Keep shard progress monotonic when parked capabilities finish after newer
  callback operations. Turlo's source-level in-process dispatch reproduced
  `NonMonotonicSignal { signal: "progress", previous: 30, actual: 16 }` while
  returning from the router to its calling test. Completion now allocates a
  fresh progress sequence instead of publishing the older admission identity,
  matching the existing timer-completion policy. The focused out-of-order
  regression preserves replay rejection, the repeated-call cleanup control
  passes, and compiled source dispatch now completes routing, HEAD, context,
  recovery, and request-child cleanup. Evidence:
  `target/goal-turlo/in-process-source-dispatch-final.log` (failure) and
  `target/goal-turlo/in-process-progress-verified.log` (three passing checks).
- [x] Accept standard-library lists returned by trait methods as comprehension
  sources. Turlo's typed validation rule returned `std.collections.List[Binary]`,
  which checking rejected as neither List nor Iterable. Comprehension inference
  now uses the existing portable-list element resolver, preserving namespace,
  arity and element checks. A source-level trait regression and 120 related
  comprehension/list checks pass (`target/goal-turlo/validation-list-regressions.log`).
  CLI/VM/native-worker tools rebuilt successfully (`target/goal-turlo/validation-bins.log`).
  The final rebuilt tools pass Turlo's direct/live validation, missing-rule
  rejection, full middleware/deadline suites and tasks OpenAPI contract
  (`target/goal-turlo/validation-complete.log`).
- [x] Preserve inferred local list types through native comprehension expansion.
  The validation form `let codes = rule.violations(value); [code | code <- codes]`
  reproduced `native_ir.comprehension_source`: `Var(codes)` had no concrete AOT
  type (`target/goal-turlo/validation-local-list-before.log`). The native pass now
  carries inferred local bindings instead of rebuilding each comprehension's
  environment from parameters; lambda and case bindings retain their scopes.
  A two-module native fixture executes a trait-returned list through two local
  bindings with populated and empty results. All 117 comprehension checks pass
  (`target/goal-turlo/validation-local-list-regressions-final.log`).
  Rebuilt CLI/VM/native-worker tools pass, and Turlo's validation implementation
  now retains the local `codes` binding. The tasks export and direct application
  checks pass (`target/goal-turlo/validation-local-list-bins.log`,
  `target/goal-turlo/validation-local-list-turlo.log`).
  The complete application run also passes live validation, missing-rule
  rejection, deadlines, routing, request context and SSE/WebSocket checks.
- [x] Normalize imported standard String identities before native generic
  substitution. Applying the shared validation pipeline to a decoded field
  exposed `Value` inferred as both `Named(std.core.String)` and `String` in the
  tasks application (`target/goal-turlo/validation-openapi-final.log`). The
  native unifier canonicalizes only the two standard String identities before
  recording substitutions. Regression checks cover both argument orders,
  primitive substitution, and rejection of Int and application-owned String.
  All 31 generic specialization/unification checks pass
  (`target/goal-turlo/validation-string-regressions.log`).
  Rebuilt CLI/VM/native-worker tools pass; the tasks OpenAPI contract that exposed
  the mismatch now passes (`target/goal-turlo/validation-string-bins.log`,
  `target/goal-turlo/validation-complete.log`).
- [x] Resolve the direct imported concrete validation-rule provider consistently.
  The restored `let rule = Nonblank; rule.violations(text)` call reproduced the
  tasks image's `native_ir.unresolved_call`
  (`target/goal-turlo/validation-direct-provider-before.log`). Checked calls and
  implementation declarations used different standard String representations in
  their trait-instance keys. The shared identity now canonicalizes these String
  spellings recursively, retaining unrelated nominal types and atom literals.
  A native three-module fixture exercises the direct call through an intermediate
  module; key tests cover nested lists and distinct identities. All 79 distinct
  overload, pruning, receiver and proof checks pass across
  `target/goal-turlo/validation-direct-provider-regressions.log`,
  `validation-direct-provider-related.log` and `validation-direct-provider-proof.log`.
  Rebuilt tools pass the tasks OpenAPI contract and direct middleware validation
  with the concrete call restored (`target/goal-turlo/validation-direct-provider-bins.log`,
  `target/goal-turlo/validation-direct-provider-turlo-final.log`).
  The full final run also passes deadline recovery, missing-rule rejection,
  routing, request context, channels and live validation. An initial run stopped
  on disk exhaustion; removing two unused obsolete test executables allowed the
  unchanged verification command to complete.
- [ ] Preserve module names when substituting a trait's type parameters.
  In Turlo, a `JsonFilter[Decoder, Input]` method returning
  `Result[Input, InputError]` imports `InputError` from `turlo.Input`.
  Checking an implementation for `TaskDraft` incorrectly expects
  `turlo.tasks.Http.TaskDraft.InputError`. Verify that the implementation
  type-checks with both `Input` and `Value` as the parameter name.
- [ ] Retain private helpers referenced in early returns from generic trait methods. In Turlo Processes.attempt, `when { true <- remaining > 0 } else { _ -> process_expired(command) }` passed checking but the native image reported `native_ir.unresolved_call` for `script.CheckProcesses.turlo.Processes.process_expired/1`. A minimal project with Work, Queue, Tracing, Operations and Processes reproduced this. Building the ProcessError locally and returning Err works.
- [ ] Check script entry identity after a rename with unchanged source. Reusing the processes build directory after renaming Processes.terls to CheckProcesses.terls twice reported a missing selected entry module. A distinct build directory and changed script text compiled successfully.

- [ ] Lower nested Terlan HTML constructors inside receiver calls. In the Turlo provider fixture, `letter.html(Welcome(name = name))` produced `native_ir.cast_source` with an unresolved Welcome constructor. Include the equivalent typed helper returning `Template.Html` in the regression test.
- [ ] Support direct `Process.current[Multipart]()` as the private recipient field of a mailbox record. In `turlo_mail.Testing.multipart_inbox` the inline intrinsic failed `native_ir.unsupported_application_function` during record construction.

- [ ] Preserve typed callbacks and captured receivers during native lowering for streaming providers. In Turlo storage a lambda forwarding `source.read_chunk(offset, limit)` failed `native_ir.closure_signature`. A callback record in signed download dispatch failed `native_ir.unsupported_application_function`. Test direct and wrapped callbacks against the working recursive trait version in `turlo_storage.Files`.
- [ ] Cover captured string receivers in list comprehensions. Slicing each path with `prefix.byte_size()` in `Volume.entries` failed `native_ir.closure_capture`. Passing a precomputed integer to a helper works. Also cover recursive `block(data.concat(data))` on Bytes, which left an unresolved concat receiver in native lowering in the large transfer fixture.

- [ ] Preserve loader targets and captures through native transaction callbacks.
  In Turlo PostgresCache, a helper `resolve(store, scope, key, ttl_ms, load)`
  which calls `PostgresSessions.transaction[Json](store.#pool, (connection) ->
  fill(connection, store.#name, scope, key, ttl_ms, load))` passes checking.
  The generated orders script in `make test-cache-db` fails native compilation
  with `native_ir.dynamic_target_profile` in the specialized transaction
  factory. Calling Postgres.transaction directly reports `native_ir.closure_capture`
  for the parameter `scope` in the closure factory for Features.value.
  Cover loaders passed as named functions and closures capturing a path.
- [ ] Preserve module ownership for closures created by imported generic route
  builders. In Turlo PostgresBroadcast.mount, calling `catch_up(source,
  request, open_pool)` from a GET callback in the trait-constrained method
  checks but the orders server build reports `native_ir.unresolved_call` for
  `orders.Http.turlo.PostgresBroadcast.catch_up/3`. Binding the lambda to a
  local and referencing it from a nested route group instead gives
  `native_ir.function_value_target` for `changes/1`. Cover both forms with
  the generated consumer from `make test-live-db`.
- [ ] Align checked and native visibility for private middleware trait providers
  passed to imported generic functions. Private application implementations pass
  checking but fail native admission with `native_ir.unresolved_call` for the
  application's concrete provider called from `turlo.RouterFilters`. Public
  implementations get past this boundary. Either preserve the checked private
  provider authority or reject this usage consistently during checking.
- [ ] Infer output-only generic parameters from private call-site
  implementations of imported declaration-head constraints. After migrating
  Mario from removed trailing constraints, an imported
  `execute[Strategy, State, Setup, Failure]`
  constrained by `Opening[Strategy, State, Setup, Failure]` and
  `Session[Strategy, State, Failure]` cannot infer `State` and `Failure` from
  private implementations declared in the calling module. The equivalent
  public-provider inferred call and explicit-type-argument call pass. The
  failure is incorrectly attributed to the selected `execute` import and
  reports `Opening[LocalStrategy, T0, LocalSetup, T1]` rather than resolving
  `LocalState` and `Int`. Preserve caller-local private implementation evidence
  through imported head-bound inference, source interfaces, and native
  specialization. Mario's focused regression is
  `validate-generic-head-private-impl`; exact evidence is retained at
  `target/roadmap-0.0.11-mario/generic-head-private-impl-latest.log`.
- [ ] Preserve trait implementations declared in focused test modules when
  selecting imported generic functions and receiver methods. Mario's reduced
  provider/consumer fixture proves that the same imported receiver, generic
  intersection, output-only state/failure parameters, nested generic result,
  and named event all pass when the concrete implementations live in package
  source (three native tests pass), but an equivalent `pub impl` declared in
  the test module is invisible even with all four generic arguments supplied
  explicitly. The checker reports `no impl for receiver method start / 3` and
  lists unrelated runtime traits. The production consequence is broader:
  `SessionBacktestDriverTest` can no longer satisfy test-local
  `SessionOpeningFsm`, `SessionBarStrategyFsm`, or `SessionLifecycleFsm`
  evidence and leaves state/failure as `T0`/`T1`. Reproduced with compiler
  artifact SHA-256
  `08def7a7e03e0edcdd14f7e6af25f7fa9b0d9a51732007e98697dc8b99b11fdc`
  at source revision `245944b12`. Preserve test-local implementation evidence
  through imported call and receiver selection without publishing test roots
  as package interfaces or assigning package coverage ownership to them.
  Acceptance must cover inferred and explicit generic arguments, one and
  multiple trait bounds, free functions and receiver methods, and native
  execution. Reduced and Mario evidence is retained at
  `target/roadmap-0.0.11-mario/generic-receiver-test-local-impl-failure.log`
  and
  `target/roadmap-0.0.11-mario/session-driver-test-local-impl-failure.log`.
  The rebuilt development compiler artifact
  `26c6a0c01f6d8bfbe7aa3e2cabff8832cca40cb56b9c0a066b46d21881fab160`
  still reproduces the reduced explicit-generic receiver failure in 1.08
  seconds at 133,728 KiB peak RSS. Fresh evidence is retained at
  `target/roadmap-0.0.11-mario/generic-receiver-test-local-impl-latest.log`.
  The synchronized release artifact
  `50dc92b2b70779f82aa0f7df183ffcd8d52a93f96e9442e508f8d0d4acc23fa5`
  still loses both families in one focused five-root source check: local
  `BarStrategyFsm[TestStrategy, ...]` evidence disappears from every imported
  bar-driver call, and local `SessionOpeningFsm`, `SessionBarStrategyFsm`, and
  `SessionLifecycleFsm` evidence disappears from every imported session-driver
  call. Cascading generic state projections then become unresolved or
  ambiguous. The check failed in 9.42 seconds at 420,568 KiB peak RSS; exact
  output is retained at
  `mario/target/contract-aware-basket/stock-type-dependent-tests-source-check.{log,time}`.
  Additional focused case on debug `3ffa01ab`: from Mario run
  `terlc check tests/trading/backtest/application/ExecutionAdmissionFixture.terl tests/trading/backtest/application/CompletedIdentifiedSessionBacktestTest.terl`.
  At `execute_configured_batch` the checker demands
  `SessionOpeningFsm[EvidenceStrategy, T0, Int, Int]` despite the local
  implementation naming `ControlState` and `EvidenceStrategyFailure`, then
  reports ambiguous `validate/0`. Investigate inference of distinct provider
  and strategy failures, including the comparison to a setup-only error.
  Do not omit the support module (an unrelated missing import results).
  Production SPY runner source passes. Evidence:
  `mario/target/goal-continuation-2026-12-13/latest-compiler-3ffa01ab/check-offset-with-fixture.log`.
- [x] Preserve method-generic parameters and bounds of explicit trait
  implementations through syntax output and Core IR. Both stages had discarded
  this metadata, leaving `Named(Filter)` in native specialization of
  `RouterFilters[Routes].filter[Filter]`. Method-generic receiver calls now execute
  direct captures and forwarded generic callback factories with distinct concrete
  values. Verified 208 receiver-related tests and seven implementation-lowering
  tests, including metadata serialization and cross-module native execution,
  plus 150 syntax-output tests. The rebuilt compiler generates and serves Turlo's
  middleware example; its receiver-composition, ordering, early-response, group
  isolation, and missing-implementation checks pass. Existing tasks composition
  also passes.
- [x] Replace callable trailing trait-bound syntax with direct trait-typed
  parameters. The supported receiver form is
  `(router: Router) filter(filter: RequestFilter): Router`; its concrete
  implementor is inferred and statically specialized. Explicit first-order
  relationships use forms such as `decoder: JsonFilter[Decoder, Value]`.
  Nested, higher-kinded, and output-only obligations retain the existing
  declaration-head constraint syntax.
  The three callable `ConstraintList` grammar positions and their lowering
  support have been removed. The compiler rejects
  `filter[Filter](filter: Filter)[RequestFilter[Filter]]: Router`.
  Rejection coverage includes functions, receiver methods, trait and impl
  methods, interfaces, scripts, and formatting. Formatter and interface output
  no longer emit constraints after parameters. Standard-library, compiler,
  semantic-query, and Turlo fixtures have been migrated; historical evidence
  snapshots remain unchanged.
  The experimental self-hosted parser also rejects trailing lists and reads
  declaration-head constraints; all 14 selected Terlan parser tests pass
  (`target/goal-turlo/trailing-rejection-self-host.log`).
  The rebuilt CLI rejects the exact old receiver spelling and accepts a direct
  `RequestFilter` parameter (`trailing-rejection-cli-negative.log` and
  `trailing-rejection-cli-positive.log`).
  Prior verification covers imported aliases, independent implementors, negative
  conformance, type-name shadowing, captured callbacks, linked return types,
  interface round-trips, and unchanged Core obligations. Evidence:
  `target/goal-turlo/multi-trait-final-compiler.log`,
  `multi-trait-interfaces.log`, and `remaining-bounds-*.log`.
  Bare multi-argument traits, inferred named witnesses, and nested/higher-kinded
  direct parameter annotations are outside the implemented shorthand; their
  existing explicit generic-head forms remain available.
  Final broad compiler verification: 2,741 passed, one ignored, and one failing
  relocated-router native-layout regression recorded separately below
  (`target/goal-turlo/trailing-rejection-compiler-final.log`). This includes all
  572 syntax tests and 30 interface-rendering tests. Migrated JavaScript
  interpolation and VM generic-trait result-layout tests also pass.
  The rebuilt compiler passes full `make test-middleware`: application build,
  in-memory filters, served ordering/early responses, all seven route methods,
  named URL round-trips, and request identity/trace isolation. Evidence:
  `target/goal-turlo/trailing-rejection-turlo.log`. The tasks application's
  composition check also passes with the pinned PostgreSQL package.
  Candidate commit `22e235847` integrates the grammar, lexer, formatter, std,
  self-host and compiler-fixture migration. All 109 grammar/lexer/generator
  tests pass; the regenerated parser accepts 4,250 std and migrated sources
  and rejects four retired callable forms. This recognition gate found two
  additional qualified-bound migrations in `std.js.Callable` and
  `std.js.ReadonlyRecord`, and two stale grammar summaries; all were corrected.
  Commit `d4b3494a6` also migrates the type-fuzz contract template: 133 generator
  tests, strict Clippy and a generated multi-module source check pass.
  Full compiler typechecking, native execution and final admission of these
  commits remain pending. Logs and exact input identities are retained under
  `target/compiler-push-2026-12-12/trailing-constraint-*` and
  `target/compiler-push-2026-12-12/type-fuzz-head-bound-*`.
- [ ] Migrate every first-party plugin package before releasing removal of
  callable trailing constraints. Recorded `terlan-polars` HEAD `f7dd9d6`
  contained 63 removed `(...)[Trait[...]]` declarations, all in
  `src/polars/DataFrame.terl`; the 0.0.11 compiler rejects the first at line
  583 before any Mario application source is checked. Convert these to
  declaration-head bounds (or direct trait-typed parameters where applicable),
  run the complete Polars source/native/interop suite, and update the package's
  compiler compatibility contract. Add a release gate that checks every pinned
  first-party package against the candidate grammar so a compiler syntax
  removal cannot be marked complete while a supported plugin still emits it.
  **15 December package gate.** On isolated compiler tree `d38fd91aa4d9`,
  `make release-first-party-grammar-check` passed in 49.63 seconds with
  ndarray `da714c6`, OpenCV `d9ae836`, Polars `166cde6` and PyTorch
  `ddcfb8c`. The check type-checked the libraries, regenerated the ndarray
  and OpenCV bindings and parsed 792 standalone files. Regeneration exposed
  five enum conversion errors in ndarray `317915a` that checking the stored
  modules missed. The corrected generator passed 247 ABI file checks and
  seven invalid metadata cases. Separate controls rejected a missing Git
  revision and a removed trailing bound in a test module. Both cleaned up
  their temporary exports. Repeat with the downloaded release candidate.
  Formatting and native interoperability remain separate release checks.
  Follow-up: Polars commit `5172936` migrates all 63 declarations to head bounds,
  requires compiler 0.0.11, and is pushed to its remote `main`. Source checking
  and formatting pass on development compiler `2b9a1b7a4bdfa833`; source checking
  and all 84 Terlan tests across 34 groups pass on candidate `117c85ee` with the
  existing real helper. Candidate `117c85ee` still has the older formatter;
  the pending compiler grammar/formatter migration remains separate work. The
  native Rust suite was stopped incomplete after dependency rebuilding reduced
  shared disk headroom to 3.8 GiB. Keep this gate open for the Rust suite,
  interop matrix, other first-party packages and the final compiler revision.
  Package evidence: `terlan-polars/docs/COMPILER_0_0_11_MIGRATION.md`; compiler-side
  identities/logs: `target/compiler-push-2026-12-12/polars-head-bounds-*`.
  Package CI run `48995980303` subsequently failed on `TL0603`/`TL0605`
  import ordering/grouping in validation scripts, not on the native suite.
  Follow-up commit `5fcf0a0` normalizes all seven scripts/fixtures with the
  development formatter and is pushed to Polars `main`. `make scripts-check`
  passes locally, including script typechecking, lint and formatting. Evidence:
  `target/compiler-push-2026-12-12/polars-script-imports-check.log`. This closes
  the observed script failure only; remote CI and the full package gate remain
  required.
  Hosted follow-up run `48997322347` on package `5fcf0a0` and remote compiler
  `245944b12` passes all 224 native Rust tests with
  `real-polars,plotly-html,plot-png`, all 84 Terlan tests, the row-budget and
  sealed cursor-error examples, and API parity. It then fails `fmt --check src`
  because the remote compiler formatter predates the pending head-bounds
  migration. Native-suite evidence is now available despite the earlier local
  disk limit; final-compiler, formatting and interop gates remain open. Package
  evidence is committed/pushed as `d7fe4f2`; full hosted log:
  `target/compiler-push-2026-12-12/polars-ci-5fcf0a0.log`.
  Mario's latest adjacent-package check confirms that current Polars HEAD
  `d7fe4f2120b3ecd4e75c4c4e36abc8170548b30a` no longer blocks at the removed
  grammar: `DataFrame.terl` source-checks with debug compiler artifact
  `dcbf241b5d2d9f821d221fc72338414c163304387328c99500e59859f1bed88d`
  in **8.30 seconds** at **247,672 KiB peak RSS**. Evidence is retained at
  `mario/target/goal-continuation-2026-12-12/polars-dataframe-current-check.{log,time}`.
  This closes Mario's observed parser boundary, but not the still-required
  final-compiler format/interop release gate.
  Exact evidence is retained at
  `target/roadmap-0.0.11-mario/polars-dataframe-trailing-constraints.log` and
  `session-boundary-replay-application-check.log`. Mario's new timezone-aware
  exchange-calendar adapter is blocked at the same dependency parse boundary
  before its own source can be checked; that evidence is retained at
  `target/roadmap-0.0.11-mario/session-calendar-csv-source-check.log`. The
  complete typed session-close SPY gate verifies both pinned data inputs and
  reaches the same parse boundary in
  `target/roadmap-0.0.11-mario/full-spy-session-close-backtest-check.log`
  after 10.91 seconds at 180,248 KiB peak RSS. After Mario made Alpaca's
  eligible-trade-only minute emission explicit and passed all 26 Polars-free
  session-replay tests, the gate was repeated against the same compiler and
  Polars revisions; it again stopped before Mario typing after 11.12 seconds
  at 181,148 KiB peak RSS. A further retry with debug compiler artifact
  `6d83c42dc875451e705cad9f9401a161f0df747f1b1b9e2c7c8924429ae6c70d`
  still rejects the same dependency before Mario typing after 11.22 seconds at
  178,252 KiB peak RSS. Formatting the dependency directly also reports only
  the location-free `unexpected token; expected ':'`, so the release gate must
  retain the line-level syntax inventory rather than relying on that diagnostic.
  Fresh evidence is retained in
  `target/roadmap-0.0.11-mario/full-spy-session-close-backtest-check-latest.log`
  and `target/roadmap-0.0.11-mario/polars-dataframe-fmt-current.log`. Mario's
  dedicated optimized identified-session runner reaches the identical package
  parse boundary before its own source is checked in 12.89 seconds at 178,952
  KiB RSS; evidence is retained at
  `target/roadmap-0.0.11-mario/session-runner-source-check.log`. A 2026-12-12
  retry with compiler artifact
  `59cb67d3478aed64b6d9acb0db33f89954bc46258bbb715617853a4bf863efa2`
  verified the corrected 1,709-session calendar and both pinned digests, then
  stopped at the same first Polars declaration before Mario typing in 10.86
  seconds at 181,008 KiB peak RSS. No market row was executed. Evidence is
  retained at
  `target/roadmap-0.0.11-mario/full-spy-session-close-backtest-check-59cb67d.log`.
  The dedicated runner was rechecked after its minute/model cadence split with
  compiler artifact
  `9ba5b89c03ce729c1b1cd51d286a9e61c40bf7f13e064e4bbf54b21555749cc5`;
  all 63 stale Polars declarations remain and the first still rejects before
  Mario typing after 10.95 seconds at 187,940 KiB peak RSS. Evidence is
  retained at
  `target/roadmap-0.0.11-mario/session-runner-check-current.log`. Mario then
  centralized the full test and optimized executable on one pinned SPY
  configuration and strengthened acceptance to require 664,285 replayed minute
  bars, 3,418 lifecycle decisions, evidence that the long-flat deployment
  policy constrained short targets, at least one submitted and filled order,
  zero risk rejections, and zero pending orders. Source checking that shared
  contract with compiler artifact
  `356fb598aebe7b08d8c26fea0170434bd5d463122eb246ca27835f6c0b697bce`
  still stops at the unchanged Polars grammar boundary before Mario typing in
  11.28 seconds at 179,348 KiB peak RSS. Evidence is retained at
  `target/roadmap-0.0.11-mario/full-spy-pinned-contract-check.log`.
- [ ] Add end-to-end Terlan Polars regressions for IANA timezone assignment and
  epoch conversion. The source and native adapter expose
  `Expr.replace_time_zone/3`, `Expr.convert_time_zone/1`, and
  `Expr.timestamp_nanoseconds/0`, but the current real-Polars temporal test
  covers timestamp extraction only from naive datetimes. Execute named-zone
  conversion for winter and summer dates, verify distinct UTC offsets, and
  cover ambiguous and nonexistent local-time policies with exact epoch values.
  Include source-level receiver composition and native execution so Mario's
  exchange-calendar adapter does not become the first integration test of this
  public package capability.
- [ ] Preserve documentation comments on methods inside trait implementation
  blocks during formatting. Running `terlc fmt --write` on Mario's new
  `Validate` implementations removed the `/** ... */` comments immediately
  preceding `validate/1` while retaining the method itself. Reproduce with a
  domain-neutral documented trait, documented implementation method, and
  receiver method; require parse/format/parse stability, idempotent output, and
  documentation-model retention for both `impl` and `pub impl`. Mario evidence
  is in
  `packages/trading-data/src/trading/data/calendar/SessionCalendarCsvSource.terl`
  and
  `packages/trading-backtest-application/src/trading/backtest/application/SessionCloseMovingAverageBacktestSpec.terl`.
  The defect remains exact on immutable compiler artifact
  `6a4275295cd63725e1836c679f1358d6719dcc03ac91ff7050357d9ec204b226`.
  Eight independently documented `Validate` methods in Mario's core backtest
  report, run state, run configuration, market observation, lifecycle delta,
  lifecycle statistics, risk-rejection ledger, and step types all pass source
  checking and focused documentation lint. Formatting copies of those files
  removes exactly the eight method comments while
  retaining each surrounding implementation comment and method body. Exact
  before/after sources, diff, hashes, statuses, and timings are retained at
  `mario/target/goal-continuation-2026-12-12/impl-method-doc-retention/`.
  A complete Mario formatter audit on compiler artifact
  `3ca013efdb40a6cde484e0a36ca2689479612b5c0715ffbcee4623d30189d356`
  found no remaining parse errors after the `when` migration, but requested
  rewrites for 1,518 files. Do not apply that repository-wide rewrite until
  documented implementation methods are proven lossless; preserve the audit at
  `target/roadmap-0.0.11-mario/mario-fmt-check-current.log` as the migration
  inventory.
- [ ] Let `terlan-quality` enforce documentation on all selected declarations,
  not only public API. Mario's source standard requires justification for
  private types, constructors, receiver methods, and module helpers because
  private accounting and transition code still carries causal and financial
  invariants. Add an explicit all-declarations visibility mode rather than
  changing `TL0006`'s public-API default. It must distinguish declarations from
  local bindings and call expressions, inspect methods inside `impl`/`pub impl`,
  preserve exact source locations, support selected files and directories, and
  participate in incremental lint caching. Generated sources may be excluded
  only by their existing generated-source identity, not a Mario allowlist.
  Acceptance requires positive and negative domain-neutral fixtures for private
  structs, constructors, free helpers, ordinary receivers, and implementation
  methods, plus a focused Mario backtest slice with zero findings.
- [x] Correct existing angle generic-head parameter lowering. `<T: Trait>`
  previously recorded `T: Trait` as the generic parameter name and lost its
  obligation; trait methods also included head constraints in the binder list.
  Lowering now separates binder names from bounds for functions, receiver
  methods, and trait methods. Head-list splitting uses lexer tokens so arrows
  and quoted punctuation cannot split nested constraints. Verified native
  receiver dispatch, exact parser metadata, and all 571 syntax tests, including
  the corrected two AST golden fixtures. Evidence:
  `target/goal-turlo/remaining-bounds-angle_generic_bounds.log` and
  `target/goal-turlo/remaining-bounds-syntax-final.log`.
  Integration status (2026-12-12): these fixes remain in the main worktree,
  outside admission candidate `b319c9c`. The preserved baseline compiler
  `bcb4d03` still formats `<T: Show>` into invalid `[T: Show]` and mixes
  explicit trait-method head constraints into the binder list. All three
  formatting round trips fail on reparse; records and exact compiler/source
  identities are in `target/compiler-push-2026-12-12/angle-bound-format-baseline/`.
  This confirms the need to integrate the existing fix before release, not a
  new claim that the worktree fix is unimplemented.
- [x] Preserve provider-owned value identities when specializing generic
  application composition into a consuming module. The second Turlo application
  test exposed an unqualified `ResponseLabel` constructor, then a private
  `accepted` handler used as a function value. Template qualification now retains
  local constructor and callable identities and respects lexical bindings in
  parameters, lambdas, lets, cases, try clauses, and comprehensions. Reachability
  retains qualified callback values after specialization. The native regression
  executes constructors with the same name but different layouts in provider
  and consumer modules, private handler values, and shadowed callbacks.
  Closure lifting now preserves explicit lambda parameter types even without
  an expected callable type, and profile forwarding traverses local bindings
  only when their evaluation and the tail-call arguments cannot suspend.
  Evidence: `target/goal-turlo/composition-constructors.log`. The second Turlo
  application passes isolated settings, real/fake service and captured-route
  checks, plus default/configured/invalid served startup cases
  (`target/goal-turlo/middleware-composition-final.log`).
  All 292 related generic-specialization, constructor, higher-order, closure,
  reachability, continuation-composition, and tail-call checks pass
  (`target/goal-turlo/composition-related-final.log`).
  Final rebuilt compiler binaries pass the same served startup cases and the
  middleware and tasks application composition checks
  (`target/goal-turlo/composition-applications-final.log`).
- [x] Preserve the payload type of a branch-produced optional value through
  generic JSON encoding. A handler joining `Some(value)` with a second
  `Request.param` lookup passes type checking but fails native lowering at
  `Json.encode(value)` with `native_ir.generic_argument`. Found while adding
  wildcard URL round-trip tests. Reproducer:
  `target/goal-turlo/OptionalCapture.terls` fails independently with `terlc run`
  (`target/goal-turlo/optional-capture.log`); initial build evidence:
  `target/goal-turlo/wildcard-http-inference.log`.
  Native branch inference now retains an existing result type that covers all
  concrete branches, so `Option[String]` covers its `Some[String]` variant.
  Regression checks cover both branch orders, incompatible payload rejection,
  and executed primary/fallback/absent cases. All 54 specialization and 44
  related case-lowering/receiver tests pass (`optional-capture-regression.log`
  and `optional-capture-related.log` under `target/goal-turlo`). The rebuilt
  compiler runs the original reproducer (`optional-capture-after.log`) and
  Turlo's Terlan composition script, including all three JSON capture cases
  (`optional-capture-turlo.log`).
- [x] Honor the resolved `request_timeout_ms` in the HTTP host. The setting was
  accepted and written to effective configuration but never reached request
  execution. Plain and TLS service factories now pass it to the package-owned
  ingress/admission pipeline using the existing VM protocol timer. One deadline
  spans body reading and handler/channel admission; expiration returns 408/504,
  drops pending work and uploads, and cancels channels before transport handoff.
  This is cooperative enforcement, not synchronous preemption or an exposed
  application cancellation API. All 506 HTTP package tests, a production TLS
  timeout/recovery regression, 13 source-channel/configuration tests, and the
  packaged Turlo deadline and middleware checks pass. Evidence under
  `target/goal-turlo`: `request-deadline-http-package-full.log`,
  `request-deadline-server-final.log`, `request-deadline-related.log`, and
  `request-deadline-turlo.log`.
- [x] Keep source clock observations in the serving host's monotonic clock
  domain. Exposing a host deadline revealed that untrusted request execution
  sent `Clock.monotonic_time_ns()` to a capability worker with a different
  process-local origin, producing invalid remaining budgets. Both serving
  owners now dispatch the exact registered, nonblocking clock bindings locally;
  other capability authority and worker requirements remain enforced. Tests
  exercise both owners without trust or an available worker, retain entropy's
  worker requirement, and verify deadline/recovery through production TLS
  (`target/goal-turlo/context-deadline-serving.log`, three tests passed).
- [x] Expand default and named call arguments inside trait implementation
  methods. Channel handlers type-checked `Sse.endpoint()` and
  `WebSocket.endpoint()` but native lowering retained zero arguments and failed
  to resolve their two-argument functions. The default-argument pass now visits
  implementation methods as well as ordinary functions and receivers. Six
  regressions pass (`target/goal-turlo/channel-factory-defaults-verified.log`);
  Core output before/after records the missing and restored argument slots.
  The rebuilt compiler builds and serves the Turlo channel example.
- [x] Skip helper-only modules when choosing an implicit native application
  entry. Adding `middleware.Channels`, which sorts before the existing modules,
  previously produced an empty executable-root set. Both normal and low-memory
  builds now choose a project module with an executable entry or function
  exports, retaining explicit-entry selection and `.Main` preference. Imported
  dependencies are excluded from this fallback selection. A regression builds
  the same helper-first project in both modes and checks the selected image;
  the Turlo application also builds successfully.
- [x] Stop lambda clause-head detection at declaration terminators. A preceding
  function ending in `if`, `case` or `try` could cause a lambda inside the next
  trait implementation to be classified as a grouped clause head, rejecting
  valid channel producer code. The projection now respects non-member dots;
  all 32 lexer tests pass, including the three preceding-expression regressions
  and existing grouped-clause/qualified-expression coverage. The rebuilt CLI
  accepts the original failing source, and its production channel test passes.
  Evidence under `target/goal-turlo`: `channel-factory-lexer.log` and
  `channel-factory-lifecycle.log`.
  Candidate integration review found that the original immediate-lambda
  regression also passes without the fix. Commit `c1b519d49` adds a
  distinguishing regression with a `let` statement before the lambda: it fails
  on parent `bbfd6893a`, then passes with the declaration-boundary correction.
  All 32 tests in that candidate's lexer suite and strict all-target Clippy
  pass. Full candidate admission remains pending; see
  [lexer boundary evidence](evidence/LEXER_DECLARATION_BOUNDARY_2026-12-12.md).
- [x] Match WebSocket manifest routes with the shared route-pattern grammar.
  Exact string lookup previously returned 404 for `/socket/11` against
  `/socket/{id:Int}`. Upgrade selection now respects typed captures, normalized
  paths, route specificity and explicit HTTP method routes, while retaining
  handshake rejection for unsupported methods on reserved upgrade paths.
  All 513 HTTP package tests pass (`channel-factory-package-final.log`), and
  production TLS factory tests pass for two typed WebSocket paths, frames,
  close, middleware denial and admission timeout (`channel-factory-lifecycle.log`),
  both under `target/goal-turlo`. Existing SSE and WebSocket admission regressions
  also pass (`channel-factory-existing-channels.log`).
- [x] Reject new child processes from parents with pending cancellation. Process
  creation previously checked only whether the parent had exited, admitting
  more work between a cancellation request and the next scheduler boundary.
  A shared process-table guard now rejects plain, linked/monitored and native
  spawn admission before identity allocation. Tests verify unchanged reduction
  accounting and relationships, no native parent resume, cancellation cleanup
  of the retained continuation, and successful independent work afterwards.
  All 93 related actor/process/scheduler/resource checks pass. Evidence under
  `target/goal-turlo`: `context-cancelled-parent.log`,
  `context-cancellation-regressions.log` and `context-cancellation-cleanup.log`.
  Request-context propagation and application-visible cancellation are covered below.
- [x] Retain internal request metadata in actor records rather than across an
  asynchronous thread-local scope. Host scopes now cover one future poll;
  scheduler admission carries its snapshot across the command channel. Nested
  actors inherit request, trace and deadline metadata with their own actor ID;
  actor transfer preserves it, and reusable service actors replace or clear it
  before entry. Five focused tests and 123 related regressions pass, including
  generated-code thread handoff, isolated parked peers, child inheritance and
  100 migrations. The CLI and native worker build successfully. Evidence under
  `target/goal-turlo`: `actor-request-context-final.log`,
  `actor-request-context-regressions.log` and `actor-request-context-bins.log`.
  The detached-work API remains open; application-visible cancellation is covered below.
- [x] Connect `std.service.Context.current()` to VM actor metadata through the
  existing native-context binding contract. The service package owns the
  descriptor shared with HTTP projection; the owner runtime supplies only its
  own optional snapshot after continuation and epoch validation. Generated
  Terlan tests verify no-context reads, suspension, child inheritance and
  actor IDs, plus resumption under an unrelated polling-thread scope. Existing
  native-service grants and stale/foreign/cancelled/replayed-wait checks still
  pass. Six compiler/runtime checks, three service regressions and 521 package
  tests pass; the rebuilt CLI/VM also executes an outside-request Terlan script.
  Evidence under `target/goal-turlo`: `ambient-context-source-final.log`,
  `ambient-context-service-regressions.log`, `ambient-context-packages.log`,
  `ambient-context-outside-final.log` and `ambient-context-bins.log`.
  The rebuilt Turlo deadline/middleware suite also passes, including live
  ambient/explicit context agreement and timer preservation for HTTP and
  SSE/WebSocket admission (`ambient-context-turlo.log`).
- [x] Retain admitted request context in SSE/WebSocket callback owners and
  scope synchronous, suspendable and streaming callback entry/resumption.
  Callbacks retain the admission snapshot with their own actor ID, including
  after that deadline expires while the channel remains active. All 17 channel
  regressions pass, including live source factories and admission timeout checks
  (`target/goal-turlo/channel-ambient-context-final.log`). This does not add a
  channel cancellation signal or detached-work API.
  The strengthened streaming callback regression passes for two independent
  request snapshots and `None` under an unrelated polling scope, across native
  work, timers, repeated text wakes and dropped futures
  (`target/goal-turlo/channel-ambient-context-streaming.log`).
  The rebuilt CLI/VM/worker and full Turlo deadline/middleware suite pass,
  including accepted SSE ambient identity across suspension
  (`channel-ambient-context-bins.log`, `channel-ambient-context-turlo.log`).
- [x] Fix request cancellation leaving unlinked nested actors alive after their
  intermediate parent exits. Invocation lifetime identity now survives parent
  reaping and actor transfer; it is separate from forgeable/copyable metadata.
  Cancelling a request call exits its local nested actors before cleanup and
  releases timers, native continuations and heaps. Ordinary non-request actors
  retain independent lifetimes. The baseline regression fails before the fix;
  six targeted checks pass afterwards, including compiled Terlan nested work,
  distinct invocations with identical metadata and reusable actor rebinding.
  Evidence: `target/goal-turlo/request-cancellation-before.log` and
  `request-cancellation-scopes.log`. General request cancellation wakeup across
  shards remains open; the application-facing signal is covered below.
  Native transition resumption and capability/service dispatch reject cancellation before
  effects; a compiled native-service check verifies zero callback mutations.
  Seventy-one actor/shard/live deadline regressions and 91 scheduler/service/
  context checks pass, as does the CLI/VM/worker rebuild. Evidence:
  `request-cancellation-regressions.log`, `request-cancellation-services.log`
  and `request-cancellation-bins.log` under `target/goal-turlo`.
  Both captured-callback and live SSE/WebSocket factory regressions also pass
  (`request-cancellation-channels.log`).
- [x] Share accepted-channel work scopes across callback entries and release
  completed callbacks' child actors at SSE drain/cancellation, WebSocket close/
  cancellation and owner destruction. Terminal callbacks use a fresh cleanup
  scope, released on completion, failure and future abandonment. Host scope
  propagation crosses dedicated scheduler entry and restores ambient state
  after each poll. Typed cleanup control visits existing protocol generations
  without recreating retired resources; equal scheduler numbers on distinct
  owner threads do not suppress cleanup. Fix reusable service actor creation
  accidentally inheriting the first initializing request's lifetime. Verified
  514 HTTP package tests, 70 compiler/runtime/live channel regressions and the
  rebuilt CLI/VM/worker. Evidence: `target/goal-turlo/channel-work-package-final.log`,
  `channel-work-regressions.log` and `channel-work-bins.log`. General request
  cancellation wakeup remains open; the public signal is covered below.
  A compiled-source close callback that spawns a child and then suspends also
  releases its work when the close future is abandoned, before session drop
  (`target/goal-turlo/channel-work-abandoned-close.log`).
- [x] Add actor-local `Context.cancelled()` through the package native-context
  boundary. Reads sample the parked owner's host lifecycle; cleanup execution
  has independent ownership while observing the closed channel lifetime.
  Active accepted channels remain uncancelled after admission deadline expiry.
  Fix absent WebSocket opening callbacks ending their work scope. Verified 522
  package tests and 11 compiled-source/runtime/live-channel checks, including
  late cancellation, foreign poller isolation, child inheritance and terminal
  cleanup. Evidence: `target/goal-turlo/cancellation-query-packages.log` and
  `cancellation-query-source-final.log`. Detached work and general request
  cancellation wakeup remain open.
- [x] Preserve host work identity across parked HTTP invocation states and notify
  existing owners on cancellation, abandonment and failed resume. Reuse the
  channel cleanup dispatcher at generation scope. Compiled-source tests prove
  that cancelling or dropping a migrated parent releases an idle child on the
  original owner, and dropping protocol timers/capability waits releases work
  on dedicated owners. Equal metadata never joins separate request lifetimes.
  Verified 39 invocation/context/channel regressions, two explicitly enabled
  native-worker tests and three live deadline/channel/transport tests. CLI/VM/
  worker rebuild passes. Evidence under `target/goal-turlo`:
  `request-remote-cancellation.log`, `request-remote-cancellation-regressions.log`,
  `request-remote-cancellation-workers.log`, `request-remote-cancellation-live.log`
  and `request-remote-cancellation-bins.log`.
  The rebuilt Turlo deadline check also passes body/handler timeout and later
  request recovery (`target/goal-turlo/request-remote-cancellation-turlo.log`).
- [x] Replace queued protocol resource visits with coalesced cancellation sweeps.
  The former bounded queue could reject cleanup during Drop. Each owner now has
  one pending flag, independent of control-message capacity, and registered
  resources sweep actors whose execution scopes are cancelled. Pending cleanup
  prevents parking; each loop bounds ordinary control processing. No per-request
  cleanup queue or extra protocol cleanup thread is added. Reentrant access
  retains the notification, new notifications during a sweep survive, retired
  resources remain retired, and active terminal cleanup is preserved. Twenty-three
  reactor/source/ownership checks pass (`target/goal-turlo/cancellation-cleanup-signal-final.log`).
  Concurrent publishers use atomic read-modify-write ordering, and pending
  controls still permit nonblocking readiness polls. The final combined run
  passes all 34 reactor/source/live transport checks; CLI/VM/worker rebuild
  also passes (`cancellation-cleanup-signal-verified.log` and
  `cancellation-cleanup-signal-final-bins.log` in the same evidence directory).
  The rebuilt packaged Turlo deadline/recovery check passes as well
  (`cancellation-cleanup-signal-final-turlo.log`).
  That build also exposed a missing import after a generic-inference helper
  moved; restore the test's explicit helper import and verify its branch-join test.
- [x] Verify cancellation between actor detach and import, including cleanup of
  cancelled work arriving after a destination's cancellation sweep. Import returns
  a distinct consumed/cancelled outcome after releasing actor state; preflight
  rejection still returns the complete envelope for rollback. Runnable imports
  settle the directory entry without requeueing and return their actual route so
  the caller releases the destination reservation. The compiled Terlan regression
  pauses both owners, cancels in transit after both sweeps, verifies no resume or
  retained route/queue/reservation, and executes a subsequent call successfully.
  The synthetic backend now releases continuations as well as managed heaps,
  matching the production backend's owner cleanup. All 52 enabled shard,
  invocation and cancellation tests pass. The separately gated worker integration
  test also passes when explicitly enabled, and CLI/VM/worker rebuilds pass
  (`cancellation-transfer-worker.log`, `cancellation-transfer-bins.log`).
  Evidence: `target/goal-turlo/cancellation-transfer-before.log` reproduces the
  original leak; `cancellation-transfer-verified.log` records the passing suite.
  The rebuilt packaged Turlo deadline/recovery check passes as well
  (`target/goal-turlo/cancellation-transfer-turlo.log`).
- [x] Fix HTTP completion retaining children of already-returned callbacks.
  The compiled-source baseline retains one direct-handler child and three routed
  children after successful responses. A request-bound guard tracks each callback
  scope and ends them together at completion or abandonment. Distinct scopes allow
  router recovery after a failed callback. Reusable fixed-owner actors clear their
  completed metadata and work binding before cleanup; their children retain the
  request scope. Channel admission drops its guard before opening the independent
  channel lifetime. All 28 targeted runtime checks pass, covering synchronous and
  asynchronous handlers, response middleware, recovery, short-circuiting,
  abandonment, repeated fixed-owner reuse and equal-metadata request isolation.
  Evidence: `target/goal-turlo/request-completion-before.log` and
  `request-completion-runtime.log`.
  Six context/channel/source-middleware checks and three live deadline, channel
  factory and transport checks also pass, for 37 checks total. CLI/VM/worker
  rebuilds pass. Evidence in the same directory: `request-completion-context.log`,
  `request-completion-live.log` and `request-completion-bins.log`.
  Packaged Turlo deadline/recovery and full middleware checks also pass with the
  rebuilt tools, including routing, request context and channel checks
  (`target/goal-turlo/request-completion-turlo.log`).
- [x] Fix inferred `Message.unwrap()` receiver specialization. A typed
  `Process.receive[String]().unwrap()` passed type checking but failed native
  application lowering with an unsupported generated `std.vm.Message.unwrap`
  function. Generic receiver specialization handled `Process` intrinsics but
  omitted `Message` wrappers. The receiver path now erases a checked message
  wrapper in the same way as the explicit module form, without specializing its
  intrinsic placeholder body. The live mailbox fixture compiles and executes
  inferred unwrap receivers and typed send receivers. Evidence:
  `target/goal-turlo/detached-message-receiver-before.log` and
  `detached-parent-regressions.log` (112 targeted checks pass).
- [x] Fix detached work stalling when its HTTP parent fails. The live baseline
  returned HTTP 500 but never executed the detached child's timer/file write.
  Native entry and resume wrappers now schedule independent resident waits on
  success and error, after releasing the shard borrow. This also covers fixed
  immediate calls without relying on successful response materialization.
  Live checks cover abnormal exit before a wait and after timer/capability waits,
  and mailbox reactivation after an I/O wait. All 112 targeted checks pass
  (`target/goal-turlo/detached-parent-before.log`, `detached-parent-regressions.log`).
  The queued-message race during I/O is addressed below.
- [x] Fix detached mailbox reactivation losing messages queued during I/O.
  The live baseline wrote only the first message even though the second had
  already been delivered (`target/goal-turlo/detached-mailbox-before.log`).
  After a host I/O wait, a detached actor retains the same host task, route and
  generation while waiting for mail. Its first poll attempts queued messages; subsequent sends
  notify its registered waker. Cancellation wakes and releases the waiter.
  Receive waits no longer release capability-resource ownership between messages.
  Transferring a host-owned mailbox wait is rejected before execution state is
  detached; a regression verifies rollback preserves the actor and subsequent
  cancellation releases the continuation and waker. Live source checks verify
  delayed and already-queued messages with a JSON resource retained across both
  waits. All 113 targeted checks pass across runs: 112 pass in the combined run,
  whose live case exceeded its 180-second subprocess deadline under concurrent
  load, and the isolated live case passes in 36 seconds. Evidence:
  `target/goal-turlo/detached-mailbox-final.log`, `detached-mailbox-live.log`.
  CLI/VM/worker rebuilds pass (`target/goal-turlo/detached-parent-bins.log`).
  The rebuilt packaged Turlo deadline/recovery and full middleware suites also
  pass, including routing, context and SSE/WebSocket checks
  (`target/goal-turlo/detached-parent-turlo.log`).
- [x] Rotate standalone resident capability dispatch by actor ID. Turlo's
  deadline actor previously monopolized clock reads until timeout and
  cancellation of a pending child aborted the root before dispatch.
  Reclaim cancelled resident waits, including blocked mailbox reads,
  and close their helper resources. Treat local cancellation as satisfied
  after exit and reaping while rejecting identities beyond the allocation
  watermark. Four package execution tests and three native cancellation
  tests passed. Turlo's generated application and HTTP fixture also passed
  with the rebuilt VM and trusted server. Evidence under `target/goal-turlo`
  includes `tasks-vmtest2.log`, `tasks-cancel.log`, `parallel-fresh2.log`
  and `parallel-http2.log`.
- [x] Add explicit detached actor spawning and service its external waits after
  HTTP response completion. `Process.entry[T](tag).spawn_detached()` and the
  module form retain deployment/generation ownership while clearing request,
  connection, trace, deadline and request-work cancellation ownership. Cancelled
  parents cannot spawn. Compiler lowering, native transition transport and child
  context tests cover both forms. The initial live regression proved that retaining
  an actor alone left its capability permanently parked after HTTP 202
  (`target/goal-turlo/detached-work-http-progress.log`).
  Detached capability and timer waits now receive independent tasks on the existing
  protocol owner, sharing its bounded capacity with socket tasks. Unpolled tasks
  release reservations on cancellation; shutdown drops active tasks under their
  own task identity. Host-owned detached timers wait on the monotonic clock even
  before the first capability. A live compiled application waits for a signal
  created after HTTP 202 before writing its result, and checks initial timer delay.
  All 103 targeted runtime/live checks pass, including request completion,
  cancellation, actor transfer, context and scheduler regressions
  (`target/goal-turlo/detached-owner-regressions.log`). CLI, VM and worker rebuilds
  pass (`target/goal-turlo/detached-owner-bins.log`). The rebuilt packaged Turlo
  deadline/recovery and full middleware suites also pass, including routing,
  request context, SSE and WebSocket checks (`target/goal-turlo/detached-owner-turlo.log`).
  This does not complete the
  broader detached-work lifecycle: bounded execution
  before the first wait remains open. Failed parents and mailbox reactivation are
  verified above.
- [x] Fix nested process identity lowering in message construction. The compiled
  Turlo fairness fixture rejected
  `target.send(Message.wrap[Process[String]](Process.current[String]()))`
  with `native_ir.unlowered_suspension_context` while lowering `probe/1`
  (`target/goal-turlo/detached-yield-completion-final.log`). Yield extraction now
  evaluates nested intrinsic arguments before the enclosing transition, preserving
  eager argument order and the enclosing intrinsic's metadata. Both the receiver
  form and `Process.send` module form execute without a separate identity binding.
  All 19 lowering, call-composition and served-owner checks pass, plus five
  compiled actor-context/cancellation checks (`target/goal-turlo/nested-process-regressions.log`,
  `target/goal-turlo/nested-process-context.log`).
  CLI/VM/native-worker rebuilds and the full packaged Turlo deadline/recovery and
  middleware suites also pass, including routing, context and SSE/WebSocket checks
  (`target/goal-turlo/nested-process-bins.log`,
  `target/goal-turlo/nested-process-turlo.log`).
- [x] Service protocol-owned yield continuations cooperatively. A baseline
  proved detached `yield_now()` ran inline through child completion
  (`target/goal-turlo/detached-yield-before.log`). Detached child yields are now
  adopted by independent protocol tasks; asynchronous callbacks return Pending
  once before resuming the exact continuation on its owner. Drop and cancellation
  retain actor/route cleanup. Synchronous callbacks retain their transition guard.
  A real protocol-owner regression verifies peer callback progress, a completion
  message after 2,048 child yields, and generation release
  (`target/goal-turlo/detached-yield-message-completion.log`). Eighty targeted
  checks pass across runs; two worker-dependent tests remain ignored. Evidence:
  `target/goal-turlo/detached-yield-verified.log` and
  `target/goal-turlo/detached-yield-completion-final.log`, with the corrected
  completion-message test above. Computation before any continuation boundary
  remains outside this fairness proof. Request-owned child scheduling is covered
  separately below.
  CLI/VM/native-worker rebuilds and the full packaged Turlo deadline/recovery and
  middleware suites pass, including routing, context and SSE/WebSocket checks
  (`target/goal-turlo/detached-yield-bins.log`,
  `target/goal-turlo/detached-yield-turlo.log`).
- [x] Verify real HTTP/1 TLS disconnect cancels request-owned execution.
  A live test first observes the handler and timer-waiting child active, closes
  the client socket, and requires their host invocation leases to release within
  three seconds despite a 60-second request deadline. A detached child survives
  the same disconnect and a subsequent healthy request, then releases on server
  shutdown. The existing transport and request lifetime implementation passes
  without production changes (`target/goal-turlo/client-disconnect.log`).
  HTTP/2 stream-reset propagation is covered separately below.
  All ten related lifecycle, scheduling, completion and live deadline checks pass
  (`target/goal-turlo/client-disconnect-regressions.log`).
- [x] Verify HTTP/2 reset cancels only its own request and children.
  Two suspended requests share one TLS connection. Resetting the first releases
  its two host invocation leases while the second and its owned/detached children
  remain active. Resetting the second leaves only detached work, which releases
  on server shutdown. Fast requests succeed on the same connection after each
  reset. Cleanup is required within three seconds despite a 60-second deadline.
  The new regression and HTTP/1 disconnect regression pass without production
  changes (`target/goal-turlo/http2-reset.log`).
  All twelve related lifetime, scheduler, deadline and connection-adapter checks
  pass (`target/goal-turlo/http2-reset-regressions.log`).
- [x] Verify serving fairness and deadlines for tail-recursive native computation.
  Million-step request-owned and detached children contain no explicit yields;
  each must resume at least eight times before its peer sends any message.
  This distinguishes compiler reduction yields from a final mailbox suspension.
  A live HTTP billion-step calculation returns 504 on deadline and the owner
  subsequently serves healthy requests. Nine compiler reduction, lifecycle,
  scheduler and HTTP regressions pass
  (`target/goal-turlo/compute-deadline-regressions.log`). This does not establish
  preemption of arbitrary native/FFI calls without continuation boundaries.
  Rebuilt CLI/VM/native-worker tools and the packaged Turlo deadline/recovery and
  middleware suites pass, including a 150 ms computation timeout, filters, routing,
  request identity and SSE/WebSocket factories (`target/goal-turlo/compute-deadline-bins.log`,
  `target/goal-turlo/compute-deadline-turlo.log`).
- [x] Preserve request ownership while scheduling spawned children on protocol
  tasks. The baseline proved request-owned yields ran inline
  (`target/goal-turlo/request-child-yield-before.log`). Both request-owned and
  detached children now park yields and timers on the serving scheduler, and
  receive/capability waits use the same bounded task admission. The VM's existing
  owner-cleanup notification wakes host tasks across every wait; exited/cancelled
  owners release those tasks without awaiting a long timer. Host child cancellation
  ends that actor while root invocation cancellation retains request-wide cleanup.
  Compiled checks verify peer progress through 2,048 yields, retained versus cleared
  request identity, cancellation of a 60-second timer, and child-failure isolation.
  Twelve focused and 48 wider checks pass, including live post-response I/O,
  protocol-owner cleanup and cross-owner cancellation
  (`target/goal-turlo/request-child-scheduler.log`, `request-child-regressions.log`).
  The final scheduling rerun and a child-only cancellation scenario also pass;
  directly cancelling a child releases its task/generation while keeping the
  request active (`target/goal-turlo/request-child-final.log`,
  `target/goal-turlo/request-child-isolation.log`).
  Rebuilt CLI/VM/native-worker tools and the full packaged Turlo deadline/recovery
  and middleware suites pass, including routing, context and SSE/WebSocket checks
  (`target/goal-turlo/request-child-bins.log`,
  `target/goal-turlo/request-child-turlo.log`).
- [x] Adopt initial detached receive waits into generation-owning protocol tasks.
  The baseline dropped the generation while its actor still awaited its first
  message (`target/goal-turlo/detached-generation-before.log`). Thirteen related
  generation, request-lifetime and scheduler tests pass
  (`target/goal-turlo/detached-generation-regressions.log`). A compiled two-image
  regression verifies original-code identity across replacement, release after
  normal actor completion, and replacement-generation release on owner shutdown
  (`target/goal-turlo/detached-generation-completion.log`).
  CLI/VM/native-worker rebuilds and the packaged Turlo deadline/recovery and full
  middleware suites pass, including routing, context and SSE/WebSocket checks
  (`target/goal-turlo/detached-generation-bins.log`,
  `target/goal-turlo/detached-generation-turlo.log`).
- [x] Fix the reproduced protocol-owner stack overflow initially observed during
  a combined channel regression run while developing request-bound factories.
  The process reported `thread 'terlan-vm-protocol-0' has overflowed its stack`
  and aborted. Isolated SSE and WebSocket regressions passed, and a subsequent
  combined run completed without overflow (11 passed, one then-unfixed
  WebSocket pattern-selection failure). Those initial runs did not establish a cause.
  Evidence: `target/goal-turlo/channel-factory-sse-isolated.log`,
  `channel-factory-ws-isolated.log`, and `channel-factory-final-tests.log`.
  The abort recurred during actor-context verification in a four-test live
  HTTP/SSE/WebSocket run (`actor-request-context-live.log`). Two debugger runs
  passed all four tests, with both fixed and randomized address layouts; neither
  produced a crash stack (`actor-request-context-stack-trace.log` and
  `actor-request-context-stack-randomized.log`). The protocol owner still uses
  its existing 1 MiB stack; those debugger runs did not identify a cause.
  The Turlo deadline check reproduced the overflow during cancellation-query
  verification. A randomized-address debugger run now captures a fault in
  `with_request_context` while entering the suspendable router, before handler
  execution (`cancellation-query-server.log`,
  `cancellation-query-server-gdb.log`). Reducing inline future state in the
  context wrapper fixes this reproduced failure: heap-pin the handler future
  and return a polling wrapper without extra async state. The same request now
  returns 504 and a subsequent request returns 200. The stack limit remains
  unchanged. A regression bounds wrapper size independently of a large handler
  future. Fifteen context/ownership/source checks, four live transport checks,
  rebuilt CLI/VM/worker and the full Turlo deadline/middleware suite pass.
  Evidence under `target/goal-turlo`: `cancellation-query-stack-tests.log`,
  `cancellation-query-stack-live.log`, `cancellation-query-stack-bins.log` and
  `cancellation-query-turlo-final.log`. Earlier untraced occurrences cannot be
  independently attributed, but their live regression scenarios now pass.
  A subsequent ordinary run also passes all four tests
  (`actor-request-context-live-retry.log`); this does not establish a fix.
- [ ] Resolve module-alias-qualified trait names in implementation declarations.
  While adding request-bound channel factories, `import std.http.{Sse}` with
  `impl Sse.Handler[Feed] for Feed` reports `unknown trait Sse.Handler`.
  Explicit selected imports (`import std.http.Sse.{Handler as SseHandler}`)
  type-check and are used by the channel example. Reproducer:
  `target/goal-turlo/ChannelTraitAlias.terls`; evidence:
  `target/goal-turlo/channel-trait-alias.log`. This is not a compiler fix.
- [ ] Investigate continuation-profile growth in ordinary sequential scripts.
  The initial flat `turlo/tests/OpenApiRoutes.terls` contract test type-checked
  but native lowering required 35,915 continuation records for `main/0`, above
  the 16,384 limit. The script constructs route sets and JSON and performs
  assertions; it has no explicit suspension. Evidence:
  `target/goal-turlo/openapi-catch-all.log`. Organizing the test into focused
  contract helpers compiles successfully; that does not
  establish a compiler fix or justify increasing the limit.
- [ ] Resolve a local constructor before an imported same-named constructor
  when selected imports expose other members of that provider. The relocated
  router regression independently fails because `app.Routes.group/3` and
  `app.ChangedRoutes.group/3` select `std.http.Router.Router/0`, whose native
  layout is absent from the source-only fixture. Keep the existing mutation
  test intact; do not make it pass by removing the local/import collision.
  Evidence: `target/goal-turlo/trailing-rejection-router.log`.
- [x] Invalidate incompatible source-check evidence when switching development
  compilers. Mario reproduction (2026-12-13): copy only `terlan.toml` and
  `src/validation` from `mario/validation/opaque-admission-constructor` into
  an empty package. In that package run `terlc check src` with the matched
  compiler/VM/worker from each snapshot, leaving source and paths unchanged:
  candidate `88a6011f` passes; development `660bb5c6` reusing the candidate's
  `src/.terlan` passes; moving only `src/.terlan` aside and rerunning the
  same development compiler fails with the nested `ObservationCount` result.
  The issue is the warm/cold disagreement, not whether the newer semantics
  should admit the constructor. A warm check must agree with the same
  compiler's cold check, including diagnostics. Test switches in both
  directions with a semantic change, including builds of the same version.
  Evidence relative to `mario/target/goal-continuation-2026-12-13/`:
  `latest-compiler-660bb5c6/compiler-switch/outcomes.txt` (0, 0, 1),
  sibling `candidate.log`, `development.log`, `cold.log`, preserved warm
  cache `latest-compiler-660bb5c6/compiler-switch-cache/`, and tool identities
  `latest-compiler-660bb5c6/toolchain/snapshot.sha256` and
  `receiver-opaque-candidate/snapshot.sha256`.
  The candidate with revision-bound interface manifests passed the switch
  in both directions. In `switch-a635-Alk6hH/`, `outcomes.txt` records
  0, 1, 1, 0, 0. Each warm log matched the corresponding cold log byte
  for byte. The source patch and binary checksums are in `snapshot.sha256`.
  The same switch passed with the exact `86c0b7685` compiler. See
  `projected-state-candidate/cache-switch-final.txt`. The affected Rust
  commands suite passed 2,177 tests with five ignored.

- [ ] Let a public same-named fallible constructor construct its opaque result
  representation without recursively resolving itself. Mario needs this form
  to admit positive observation counts without exposing their `Int`
  representation:

  ```terlan
  pub opaque type ObservationCount = Int.

  pub constructor ObservationCount {
      (value: Int): Result[ObservationCount, ObservationCountViolation] ->
          if {
              value <= 0 -> Err(ObservationCountViolation.NON_POSITIVE);
              true -> Ok(ObservationCount(value))
          }
  }.
  ```

  Both source checking and representation construction are valid when the
  public constructor has a different name. With the same name, name resolution
  selects the public fallible constructor inside its own body, infers
  `Ok(Result[ObservationCount, ObservationCountViolation])`, and reports a
  nested-result mismatch. Preserve the public call name while giving the
  defining constructor body an unambiguous representation-construction path.
  Add domain-neutral positive, rejection, interface, generic, and native
  regressions. Mario evidence is retained by
  `validate-opaque-admission-constructor` and
  `validate-opaque-admission-control`; frozen and current development compiler
  artifacts both reproduce the distinction. The focused Mario
  `MovingAverageTest.terl` retry on compiler artifact
  `3ca013efdb40a6cde484e0a36ca2689479612b5c0715ffbcee4623d30189d356`
  reproduces nested results independently for both `ObservationCount` and
  `ObservationSequence` in 13.36 seconds at 493,920 KiB peak RSS. The new
  Polars-free production integration gate reaches the same defect before
  executing its four-session replay: compiler artifact
  `08def7a7e03e0edcdd14f7e6af25f7fa9b0d9a51732007e98697dc8b99b11fdc`
  rejects `ObservationCount` after 22.82 seconds at 325,948 KiB peak RSS.
  Rebuilt compiler artifact
  `26c6a0c01f6d8bfbe7aa3e2cabff8832cca40cb56b9c0a066b46d21881fab160`
  continues to reject both `ObservationCount` and `ObservationSequence` in the
  same production integration gate after 19.50 seconds at 327,192 KiB peak
  RSS. A third domain type now proves the defect is not specific to model
  observations: the new opaque `BarInterval` admission constructor is rejected
  in 2.16 seconds at 142,640 KiB because its successful branch is inferred as
  `Ok(Result[BarInterval, BarIntervalViolation])`. The run used development
  compiler artifact
  `356fb598aebe7b08d8c26fea0170434bd5d463122eb246ca27835f6c0b697bce`.
  Evidence is retained at
  `target/roadmap-0.0.11-mario/boundary-session-moving-average-opaque-constructor.log`
  and
  `target/roadmap-0.0.11-mario/boundary-session-moving-average-opaque-constructor-latest.log`;
  the independent bar-cadence evidence is
  `target/roadmap-0.0.11-mario/core-bar-interval-opaque-constructor.log`.
  Newly rebuilt debug artifact
  `8bf5c0e24ea76590a9b1c46934fbaa1b8630fbd2bb13f53ad54659b0dc0e5998`
  continues to infer the successful `BarInterval` branch as a nested result;
  the focused coverage gate fails in 1.88 seconds at 133,428 KiB peak RSS.
  Evidence is retained at
  `target/roadmap-0.0.11-mario/core-bar-interval-8bf5c0e2.log`.
  The isolated exact compiler built for candidate `b8def68fa` was also tested
  because that candidate contains branch-local result-specialization changes.
  Artifact
  `75a4d7c437291e0622e34ecdcbbb4910b399575923513344279e2edce0221222`
  still infers the successful `BarInterval` branch as the same nested result;
  the gate fails in 2.44 seconds at 130,308 KiB peak RSS. The candidate itself
  was not admitted (its hook later rejected an unrelated 1,011-line Rust file),
  so this is diagnostic evidence rather than a release validation. Evidence is
  retained at
  `target/roadmap-0.0.11-mario/core-bar-interval-candidate-b8def68f.log`.
  The freshly rebuilt release artifact
  `c2b49a8a34ca999143cc2a90f40e52193d9f408a4ae779698b226afb1f16bb9b`
  from the same `245944b12` source revision reproduces the identical nested
  `BarInterval` result after its 4:12 toolchain build. Constructor behavior is
  therefore unchanged in both current debug and release profiles. Evidence is
  retained at
  `target/roadmap-0.0.11-mario/core-bar-interval-release-c2b49a8a.log`.
  Mario then corrected a separate acceptance-model error by introducing opaque
  `ModelObservationCount`, which distinguishes cumulative accepted model inputs
  from bounded rolling-window occupancy. Its two-test 100%-coverage gate is
  rejected by the same recursive constructor resolution in 3.74 seconds at
  134,336 KiB peak RSS on debug artifact
  `5de37fd9a2f439b7e89f418de1e408e60340ed4f66302fcc6f70159ea90ef112`.
  This fourth nominal domain type confirms that the defect blocks new correct
  modeling rather than one legacy API. Evidence is retained at
  `target/roadmap-0.0.11-mario/core-model-observation-count.log`.
  Latest rebuilt debug artifact
  `dcbf241b5d2d9f821d221fc72338414c163304387328c99500e59859f1bed88d`
  still infers the valid `BarInterval` branch as
  `Ok(Result[BarInterval, BarIntervalViolation])`; the focused gate fails in
  **1.43 seconds** at **136,448 KiB peak RSS**. Evidence is retained at
  `mario/target/goal-continuation-2026-12-12/core-bar-interval-latest.{log,time}`.
  The same defect now prevents revalidating Mario's otherwise unchanged
  adaptive-backtest package after its documentation-only migration. The
  two-root 100%-coverage command reaches `BarInterval` through the real replay
  graph and fails before executing any adaptive test after 1:27.16 at 591,420
  KiB peak RSS on compiler artifact
  `2b9a1b7a4bdfa833c3b9452960379676111439edc250e0a85d8b6d539d1cfc2d`.
  All 13 adaptive source files independently pass formatting and focused public-
  documentation lint; no application workaround was introduced. Evidence is
  retained at
  `target/roadmap-0.0.11-mario/adaptive-backtest-documentation-regression.log`.
  Latest development artifact
  `4bd1bcc425ccc36e59cd38bf4fcc439a9dafc4f97134a50dc40a2e25de53b62e`
  from unchanged source HEAD `245944b1285c` still infers the valid
  `BarInterval` branch as the nested result. The focused 100%-coverage gate
  fails in **1.65 seconds** at **135,776 KiB peak RSS**. Mario's corrected
  application-owned session-runner entry point independently passes source
  checking on the same artifact in **23.65 seconds** at **274,108 KiB peak
  RSS**, isolating the remaining failure from the former application
  receiver-ownership error. Evidence is retained under
  `mario/target/goal-continuation-2026-12-12/receiver-migration/`.
  Subsequent development artifact
  `f4b4a4ea2cc286d8682870dbce96b2d2658aa16521afeece5428d92f019753be`
  from the same source HEAD retains the identical nested-result diagnostic in
  **1.37 seconds** at **136,364 KiB peak RSS**, while the exact corrected runner
  source still passes in **18.96 seconds** at **274,892 KiB peak RSS**. Evidence
  is retained under
  `mario/target/goal-continuation-2026-12-12/latest-compiler-f4b4/`.
  Newer immutable toolchain snapshot
  `6a4275295cd63725e1836c679f1358d6719dcc03ac91ff7050357d9ec204b226`
  from the same source HEAD still produces the exact nested-result diagnostic.
  The two-source 100%-coverage gate fails in **1.43 seconds** at **136,588 KiB
  peak RSS**. Mario retained the compiler, VM, worker, hashes, exit status, and
  complete diagnostic under
  `mario/target/goal-continuation-2026-12-12/latest-compiler-6a427529/`.
  Latest immutable toolchain snapshot
  `99395be7cdc608ff7179d2a45ecff8d9679e24a6a81ec31f064de6f3dabd3879`
  from the same source HEAD also infers the valid `BarInterval` branch as the
  nested result. The focused gate fails in **1.38 seconds** at **136,936 KiB
  peak RSS**. Mario retained the coherent compiler, VM, worker, hashes, source
  revision, diagnostic, exit status, and timing under
  `mario/target/goal-continuation-2026-12-12/latest-compiler-99395be7/`.
  Frozen 2026-12-13 development artifact
  `354ad615fb400aca2fcfa343012224716bf30194a85a107e1d88def5c1995d3c`
  from source HEAD `a2f61a66bc7a` still reproduces the defect in both
  directly rooted and imported production paths. The focused `BarInterval`
  gate fails in **5.83 seconds** at **215,524 KiB peak RSS**, and the focused
  `ModelObservationCount` gate fails in **7.60 seconds** at **256,120 KiB peak
  RSS**. The production boundary-session execution fixture independently
  reaches the same invalid nested `BarInterval` result through its imported
  execution-policy graph and fails in **29.49 seconds** at **347,372 KiB peak
  RSS**. The preceding compact-session, lifecycle, and execution-admission
  gates all pass with 100% declaration coverage, so this defect is the first
  remaining model-readiness blocker for Mario's corrected full-history SPY
  session-close replay. The exact compiler, VM, worker, dirty-source identity,
  diagnostics, statuses, and timings are retained under
  `target/roadmap-0.0.11-mario/full-spy-session-close-354ad615/`. No alternate
  constructor name or exposed-representation workaround was introduced.
  The subsequent debug snapshot `fd2dbb9e` reproduces both focused failures
  (7.57 s for `BarInterval`, 7.65 s for `ModelObservationCount`). See
  `mario/target/goal-continuation-2026-12-13/latest-compiler-fd2dbb9e/`
  for the two diagnostics and toolchain hashes.
  Rechecked on the 09:40 development build `839fdd0b`: both focused
  constructors still infer nested results. Exact diagnostics and hashes:
  `mario/target/goal-continuation-2026-12-13/latest-compiler-839fdd0b/opaque.log`
  and sibling `toolchain/snapshot.sha256`.
  The imported Polars reader path also reproduces this on `839fdd0b`:
  `terlc check tests/trading/data/minute/IdentifiedMinuteBarCursorTest.terl`
  from Mario's `packages/trading-data` passes, but `make data-cursor-test`
  from Mario's root rejects `BarInterval.terl:22` before any CSV test runs.
  See sibling `cursor-continuity-native.log`. This is not a Polars runtime error.
  Matched 09:54 debug trio `32d154cc` (compiler), `028388e0` (VM) and
  `e50fccf6` (worker): different-name control passes; same-name standalone
  fixture, BarInterval and ModelObservationCount still infer nested results.
  The isolated two-receiver cycle and the production cursor also reproduce
  their respective native admission/profile errors. See command-specific
  logs, statuses and `toolchain/snapshot.sha256` under
  `mario/target/goal-continuation-2026-12-13/latest-compiler-32d154cc/`.
  Mario's Makefile now defaults VM and worker to the selected compiler's
  siblings. These failures reproduce with all three binaries explicitly pinned.
  The separately built 10:10 hook trio (`332f13b0`, `a15d75c1`, `ca5861ba`)
  repeats the same six outcomes, including the passing control. Logs and
  snapshot digests: `mario/target/goal-continuation-2026-12-13/hook-compiler-332f13b0/`.
  The 10:22 debug rebuild (`3ffa01ab`, `468372e3`, `8e8532fd`) still
  reproduces all five failures despite the passing control and passing
  runner source check. See `mario/target/goal-continuation-2026-12-13/latest-compiler-3ffa01ab/`.
  Reconfirmed on the 10:53 debug trio (`ad56e22d`, `43ea4cc5`, `838dc683`):
  `make validate-opaque-admission-control` passes; `validate-opaque-admission-constructor`,
  `core-bar-interval` and `core-model-observation-count` still reject nested
  results. Per-target logs, statuses and frozen hashes are in
  `mario/target/goal-continuation-2026-12-13/latest-compiler-ad56e22d/`.
  Cold native comparison: development `660bb5c6` rejected both production
  constructors; candidate `88a6011f` passed both tests for each type. See
  `cold-BarInterval.log` and `cold-ModelObservationCount.log` under
  `latest-compiler-660bb5c6/` and `candidate-window-88a6011f/` respectively
  in the same Mario evidence tree. Do not infer release closure from a
  shared-cache source check.
  Mario financial reporting, 2026-12-14, extends this case to two opaque
  roles over the same imported record, `StatementAmount`. In separate cold
  package copies, local release `50dc92b2` inferred a nested result for
  both `TotalAssets` and `TotalLiabilities`. Local debug `8571910f` passed
  all nine tests with 16/16 declarations covered, including imported
  structural implication over those roles. The two binaries are different
  builds. This comparison does not isolate the optimization profile.
  Reproduce from Mario with `make TERLC=../terlan/terlan/target/debug/terlc
  core-warren-chapter-01-test`. The external package must reject swapping
  the roles, supplying an incompatible row and constructing unchecked totals.
  Cold logs, exit statuses and toolchain hashes are under
  `mario/target/roadmap-0.0.11-mario/warren-chapter01/`.
- [ ] Preserve receiver methods on imported scalar-backed nominal closed types
  through alias resolution, type checking, and native lowering. Mario's
  schema-v10 instrument provenance adds documented receiver methods such as
  `InstrumentKind.name(): String`, `SettlementConvention.name(): String`, and
  `CounterpartyAssurance.name(): String`. These are ordinary methods on closed
  nominal `Int`-backed types; callers must not reduce them to raw integer field
  access or unresolved remote receiver calls.

  A focused three-test fixture importing each method under an explicit alias
  is rejected before native planning with repeated diagnostics such as:

  ```text
  field access requires struct receiver, found
  trading.domain.instrument.InstrumentKind
  ```

  A diagnostic variant of Mario's existing instrument-definition test that
  calls the same three providers under their shared source name passes source
  typing but fails native lowering with:

  ```text
  error[native_ir.unsupported_application_function]
  body-gap=RemoteCall(__receiver__:name;Int(1))
  ```

  The production schema-v10 JSON and text renderers reproduce all three aliased
  receiver diagnostics after **4:27.92** at **593,620 KiB peak RSS**. That run
  also exposed one stale direct `MinuteBarTimePolicy.interval_nanos` access;
  Mario corrected it to the existing `bar_interval_nanos()` receiver, leaving
  only the scalar-backed nominal receiver failures. Production evidence is
  retained at
  `target/roadmap-0.0.11-mario/schema-v10-instrument-provenance-source-check.log`.

  The synchronized release artifact
  `50dc92b2b70779f82aa0f7df183ffcd8d52a93f96e9442e508f8d0d4acc23fa5`
  still reproduces exactly these six production diagnostics across the JSON
  and text renderers: each of `InstrumentKind`, `SettlementConvention`, and
  `CounterpartyAssurance` is rejected as a non-struct receiver. The focused
  two-root check failed in 5.99 seconds at 188,616 KiB peak RSS. Fresh evidence
  is retained at
  `mario/target/contract-aware-basket/stock-type-report-serializers-check.{log,time}`.

  Mario then strengthened `BacktestReport` to retain its exact terminal
  `StockTypePortfolio` and `InstrumentPlanningMark` and changed both schema-v10
  serializers to unwrap raw `Price` and multiplier-aware
  `InstrumentUnitValue` only at the artifact boundary. The same release
  artifact still accepts every newly added ordinary-struct receiver and emits
  only the original six scalar-backed nominal diagnostics. The focused check
  failed in **6.09 seconds** at **188,544 KiB peak RSS**; this narrows the
  remaining application blocker without a Mario workaround. Evidence is
  retained at
  `mario/target/contract-aware-basket/typed-report-serializers-check.{log,time}`.

  The latest debug compiler rebuilt at 2026-12-12 21:09 from the same source
  revision still emits exactly those six diagnostics after Mario formatted and
  documentation-linted both serializers. Artifact
  `dcbf241b5d2d9f821d221fc72338414c163304387328c99500e59859f1bed88d`
  failed the focused two-file check in **18.50 seconds** at **244,964 KiB peak
  RSS**. Evidence is retained at
  `mario/target/contract-aware-basket/typed-report-serializers-debug-check.{log,time}`.

  The ordinary-struct control passes: one fixture imports same-named
  `micro_units()` receivers for `Price` and `SignedCashAmount`, invokes both by
  receiver type, and combines it with quantity and tick projections. All **11
  tests** pass with **3/3 `Price` declarations covered** in **54.30 seconds** at
  **552,936 KiB peak RSS** on artifact
  `eb6f2a70ab73d42b8b975092e7ac168850f42cd33511d08be1633ecfd72aea38`.
  This narrows the defect to
  scalar-backed nominal closed types rather than generic same-name receiver
  selection. Evidence is retained at
  `target/roadmap-0.0.11-mario/struct-receiver-name-control.log`.

  The compiler must retain nominal provider identity for literal closed-type
  values, select the receiver by the nominal type rather than the shared method
  spelling, preserve an explicit import alias as the callable name, and lower
  the selected method body into the native image. Cover one provider, several
  same-named providers, aliased and unaliased imports, imported interfaces,
  generic callers, and domain-neutral native execution. Do not solve this by
  requiring module-static calls or by treating a closed nominal type as a
  struct. Reproduced on 2026-12-12 with compiler artifact
  `c0b69e86598dc1a69c9ac2920d1528466340deac4e07102e81d14ec757ad9b18`
  from source `245944b1285c776230efac39b56554247f03a8e4`. Evidence is retained at
  `target/roadmap-0.0.11-mario/instrument-artifact-label-focused-test.log` and
  `target/roadmap-0.0.11-mario/instrument-enum-receiver-name-native.log`.
  A subsequent development artifact
  `eb6f2a70ab73d42b8b975092e7ac168850f42cd33511d08be1633ecfd72aea38`
  from the same source revision reproduces all nine aliased-receiver
  diagnostics in **1.23 seconds** at **125,184 KiB peak RSS**. Evidence is
  retained at
  `target/roadmap-0.0.11-mario/instrument-artifact-label-focused-eb6f2a70.log`.

  A later Mario stock-type risk fixture broadens the source-level alias defect
  to an ordinary struct receiver. Importing
  `BorrowRejectedOrder.rejection_reason as borrow_rejection_reason` and calling
  `missing.borrow_rejection_reason()` is rejected as `unknown field
  borrow_rejection_reason on struct BorrowRejectedOrder`; importing both
  same-named `rejection_reason` receivers without aliases resolves correctly
  from the receiver type. Reproduced on artifact `b976f9e2...` from source
  `245944b1285c` in 9.99 seconds at 215,940 KiB RSS. Evidence is retained at
  `mario/target/contract-aware-basket/stock-type-risk-check.log`. The fix and
  regressions must therefore cover ordinary struct receivers as well as closed
  scalar-backed nominal receivers.

- [ ] Derive the trait's receiver argument from the implementation target.
  Mario currently repeats the owner in `Validate[BinomialIntervalNoArbitrageEvidence]`
  and `for BinomialIntervalNoArbitrageEvidence`. Keep the generic trait declaration
  and the explicit receiver type. Omit the redundant argument at the use site.

  ```terlan
  pub trait Validate[T] {
      (value: T) validate(): Bool.
  }.

  pub impl Validate for Interval {
      (value: Interval) validate(): Bool ->
          value.low <= value.high.
  }.
  ```

  Here the compiler substitutes `Interval` for the trait's `T` when checking
  conformance. The trait's parameter does not enter the implementation's
  lexical scope. No special type name, implicit value or constructor is needed.
  For an applied target such as `Container[Item]`, use the complete target
  in the substitution and in the explicit receiver annotation.

  Identify the parameter from the receiver contract. Never select a parameter
  solely by its position, spelling or a coincidental match in one implementation.
  Audit inherited, marker and multi-method traits before migrating them.
  Preserve independent arguments in declaration order, including destinations
  of cross-type conversions. The intended implementation headers include

  ```terlan
  pub impl StrategyDefinition for MacdStrategy { ... }.
  pub impl SessionLifecycleFsm[State, Failure] for Strategy { ... }.
  pub impl StreamingModel[State, Input, Output, Failure] for Model { ... }.
  ```

  Resolve the owner once from the implementation target or the type being
  checked against a bound. For `[T: Validate]`, that type is the caller's
  `T`. Substitute consistently through all parameter and result positions,
  including nested types. Compare resolved signatures and report both the
  original contract and the substituted type on mismatch. Two values that
  independently satisfy a trait can have different owners. Require evidence
  of a common owner before passing one to a method requiring the other's type.
  Reject ambiguous calls when only the expected result would select an owner.

  Conformance identity includes the provider, trait, target and independent
  arguments. Preserve nominal identity, opaque boundaries, effects, ownership,
  overlap checks and dispatch rules. Use the existing type checker and native
  specialization path without new runtime conversions or dynamic type tests.

  - [ ] Document receiver parameter selection and scope in the language
    reference. Establish positive and negative fixtures before implementation.
    Verify executable EBNF and generated-parser agreement and formatter
    round trips. Keep the explicit receiver type visible.
    - [x] Document parameter selection, scope, independent arguments and
      invalid declarations in [Trait implementations](../language/trait_implementations.md).
      On December 15, compiler tree `701e14bd6f9b` accepted the extracted
      example under `fmt --check` and ran its test. The nominal owner check
      passed. A repeated argument in a bound, a repeated implementation
      argument and a conflicting receiver each produced one diagnostic.
      The documentation tree is `79340eca443056dbb21c41fc0cdc99e6695cd6d2`.
  - [ ] Check concrete and applied generic owners. Reject redundant
    `Validate[A] for A`, contradictory `Validate[A] for B`, a receiver
    inconsistent with `for`, and use of a trait parameter as an undeclared
    implementation variable. Retain legitimate `Trait[A] for B` when `A`
    is independent. Test shadowing, circular owner references, generic
    methods and nested closures.
  - [ ] Check inherited contracts, declaration-level `implements`, negative
    implementations and default methods. Default bodies may use only the
    operations guaranteed by the contract. Keep independent method parameters
    distinct even when a call instantiates them with the owner.
    - [x] Isolate the missing concrete default body on December 15. Tree
      `db31b337343d` type-checked an imported `Keep[T]` with two concrete
      implementations. The Core export recorded both conformances but
      emitted only the explicit override. Calling `echo(item.keep())`
      failed with `native_ir.generic_argument`. Supplying the same identity
      body explicitly made all three tests pass. The Polars receiver
      experiment reproduced this at `is_integer(scalar.data_type_value())`.
      The original Polars source checks and eight data-type tests passed.
    - [x] Verify the local concrete case on release-profile candidate tree
      `642e01dcb771` on December 15. Both exported bodies matched explicit
      controls. All 13 receiver tests and the independent argument case
      passed. The checker rejected an ill-typed body and a redundant owner.
      All 86 Polars tests passed before and after formatting with a cached
      native helper. Generic implementations and defaults from a separately
      compiled trait provider remain open. Replay materials are in the
      parent workspace at `_validation/default-receivers-2026-12-15`.
    - [ ] Verify inherited receiver bodies in checked exports, direct
      generic arguments and forwarded calls. Preserve explicit overrides
      and reject ill-typed defaults. Retest the Polars receiver migration
      against the compiler that will ship.
  - [ ] Round-trip interfaces and test same-named imported providers. Execute
    direct, bound and forwarded calls through native lowering. Cover a method
    returning the owner, a nested result and a second argument of the owner
    type. Reject an unrelated implementation with identical fields.
  - [ ] Migrate affected implementations, bounds and consumers together.
    Keep trait declarations generic. Verify std and first-party packages,
    cross-type comparisons and conversions, stale interface and specialization
    cache rejection, and diagnostics for obsolete owner arguments. Maintain a
    single accepted implementation form.
  - [ ] Record compiler and source identities, focused results, consumer
    execution and full release checks. Verify equivalent effects and ownership
    before closing this item.

  The original Mario inventory counted 898 public `Validate[Owner] for Owner`
  declarations and 17 `StrategyDefinition[Owner] for Owner` declarations.
  Audit `Equal`, `Ordering`, `Show`, `Persistable`, `Supervised`, `MessageCodec`,
  `ActorMessage`, `NativeTransfer` and `SendAcrossNode` in std individually.

  **Historical baseline, 2026-12-12.** Compiler artifact `75a4d7c437291e06`
  rejected the withdrawn `Self` proposal and accepted the explicit-owner
  control. Neither fixture tests the proposed omission of the implementation
  argument. The original source fixtures, hashes, statuses and diagnostics
  remain under `target/compiler-push-2026-12-12/` in `self-binding-baseline.json`,
  `SelfTraitProbe.terl`, `ExplicitOwnerProbe.terl` and their `*-baseline.log` files.

  The [December 14 receiver checks](evidence/TRAIT_RECEIVERS_2026-12-14.md)
  reproduced two independent problems. The compiler rejected the shorter
  header and accepted `Validate[Other] for Interval` with an `Other` receiver.
  The imported conversion case requires the second parameter to come from
  the target and the first to remain explicit.
  The isolated resolver passed 31 checks and reconstructed all 1,142
  positive implementation headers after including the six files under
  Mario's `trading/strategy/target` source and test directories. Keep
  the three negative declarations on `Secret` and the structural evidence
  in constrained implementations. The combined candidate passed 415 distinct
  tests, including all 14 originally failing inputs and three more `Show`
  cases in purity and interpolation tests. The same-named imported traits
  resolved their receiver parameters independently.
  Cross-module script execution and provider checks passed with shortened
  headers. An isolated migration of 580 headers in Mario's trading core
  passed the binomial evidence check and all 26 chapter 6 and strategy
  tests. Seven receiver dispatch regressions also passed. The repeat scan
  found no redundant bounds after shortening 190 in 69 Mario files.
  With both changes, nine source checks and 50 tests passed. Two more files
  passed six tests after an isolated declaration of the independent
  `Distribution` parameter. Verify cache invalidation across compiler
  versions and remaining consumers before closing this gate.
  - [x] Isolate and fix the empty-list specialization failure in
    `ScheduledSessionSetupsTest.terl` in the candidate. All three tests
    passed on both original and migrated sources. The compiler still
    rejects conflicting arguments. Nine source checks and 59 tests passed
    in the [combined run](evidence/TRAIT_RECEIVERS_2026-12-14.md#empty-list-specialization).
    Repeat on the integrated release build before closing the parent gate.
  - [x] Verify nominal identity for records named like VM handles in the
    integrated compiler. On December 15, `0df065d4b5df` read `first.item`
    from a nonempty list of `Row[Int]` but rejected the same program for
    `Entry`, `Process`, `Monitor`, `ResourceKind`, `Resource`, `Message` and
    `Iterator`. Tree `db31b337343d` checks the declaring module before
    applying a standard representation. All eight programs and 171 distinct
    Rust tests passed, including self-hosted field layouts and VM handles.
    The explicit receiver in `impl Validate for Entry[Int]` passed. A
    conflicting receiver, missing bound, repeated argument and out-of-scope
    trait parameter each failed. See the local inputs and reports in
    `../_validation/standard-handles-2026-12-15`.
  - [ ] Repeat the record and standard handle checks on the release build.
  - [x] Report obsolete implementation arguments and redundant bounds once
    per source location. Check both resolver and type checker output in the
    [combined receiver cases](evidence/TRAIT_RECEIVERS_2026-12-14.md#combined-compiler-execution).
    Tree `5b3f4b5f` emitted each obsolete declaration error twice.
    The [15 December replay](evidence/PACKAGED_ARGUMENTS_2026-12-14.md#receiver-diagnostics)
    on tree `06696d67` retained three distinct diagnostics byte for byte
    and removed both duplicates. The explicit interval receiver, nominal
    dispatch and imported script passed again.

- [ ] Investigate semantic-query provenance failures for imported trait and
  shape aliases among same-named providers. The post-migration
  `RelationsQueryTest.terl` run passes ten tests but fails
  `imported_bound_origins_follow_resolver_aliases_despite_same_named_providers`
  and `imported_shape_alias_origins_follow_provider_identity_among_same_named_shapes`.
  Local trait origins and unavailable-provider behavior pass. The cause of
  these two failures has not been established; do not report the semantic suite
  as passing. Evidence: `target/goal-turlo/trailing-rejection-semantic.log`.
  Candidate `459b4ff4b` passes its 18 semantic tests, including both named cases,
  in 117 seconds during full admission. This does not close the finding: its
  `RelationsQueryTest.terl` still embeds trailing trait bounds, while the working
  fixture has migrated three sources to `<T: Trait[T]>` constraints. The fixture
  SHA-256 values differ (`1ab58316c0c1ff9f` candidate; `8f7708a6702b7ae4`
  working tree), and the working compiler also has additional changes. Retain
  exact source/compiler identities when comparing results. Candidate evidence:
  `target/compiler-push-2026-12-12/candidate-twenty-two-admission.log`. The
  117-second run also exceeds the 60-second focused-test warning threshold.
  - [x] Isolate the current failures on December 15. Tree `db31b337343d`
    passed 9 of 12 relations tests on fixture `b8c832403b1c`. The imported
    shape test passed. All three failures had compiler artifacts rejecting
    repeated receiver arguments in the embedded Alias, Read and Show bounds.
    Removing only those arguments produced fixture `125c0185ef61`. All 12
    tests passed on both the same tree (151.05 s) and the pre-migration
    compiler `2ff34795f7bf` (121.71 s). The same-named provider, identity,
    digest and work-limit assertions are unchanged. These results do not
    establish the cause of the older two failures. Source hashes, exports,
    logs and replay instructions are in the parent workspace under
    `_validation/semantic-origins-2026-12-15`.
  - [x] Check the complete semantic package on the integrated development
    tree `db31b337343d`. All 82 test names across 11 files matched successful
    results in 401.52 s with 462,392 KiB peak RSS. Commit `175050722`
    separately passed all 12 focused tests in the staged check. Its image
    build took 65.294 s and execution took 67.374 s. A warm image on the
    integrated tree still took 76.61 s overall. Older release-profile tools
    passed the same 12 tests in 49.71 s cold and 22.62 s warm, but their
    binary revision is unverified. The evidence bundle above includes
    the test membership check, hashes and phase timings.
  - [x] Compare the same tests using release-profile tree `642e01dcb771`.
    The 12 focused tests took 56.14 s cold and 25.85 s warm. Building
    the image took 23.975 s cold and 0.258 s warm. Execution took 22.261 s
    and 18.149 s respectively. In a separate working copy all 82 semantic
    results matched declarations in 99.67 s at 397,376 KiB peak RSS.
    See `_validation/default-receivers-2026-12-15/reports/release` in the
    parent workspace. Repeat on the final release candidate.
  - [ ] Recheck the full semantic package with release tools and investigate
    the 60-second warning separately from the provider identity assertions.
- [x] Locate a generic argument mismatch at the incompatible call argument,
  not at the selected import that introduced the called function. Mario's
  observation-basis negative control correctly rejects
  `ObservationWindow[FixedIntervalObservationBasis]` where
  `ObservationWindow[SessionCloseObservationBasis]` is required, but the
  diagnostic underlines `session_sample_count` in its import selector rather
  than `session_sample_count(ObservationWindow(count, basis))`. Preserve the
  correct expected/found types while attributing the diagnostic to the call.
  The focused reproduction is Mario's
  `validate-observation-basis-generic`; exact output is retained at
  `target/observation-basis-mismatch.log` there.
  Mario has since migrated the exact consumer to the receiver form required by
  its ownership policy:
  `ObservationWindow(count, basis).session_sample_count()`. Compiler artifact
  `4bd1bcc425ccc36e59cd38bf4fcc439a9dafc4f97134a50dc40a2e25de53b62e`
  still attributes the error to the enclosing declaration signature rather
  than the incompatible receiver expression. Its message now correctly says
  that no zero-argument `session_sample_count` receiver exists for
  `ObservationWindow[FixedIntervalObservationBasis]` and lists the
  session-close candidate. Preserve that useful receiver/candidate context,
  but underline the call expression and report the required and actual applied
  receiver types there. The complete positive/negative control passes in
  **6.08 seconds** at **153,340 KiB peak RSS**; evidence is retained at
  `mario/target/goal-continuation-2026-12-12/receiver-migration/observation-basis-generic-final.{log,time}`.
  **December 14 validation.** Linux debug compiler SHA-256
  `93bb1fcef089803f21a3415903c4c2de935b053e89263ac567f9e48dd504e7ca`
  preserves generated call, callee and argument byte ranges through
  syntax lowering. The type checker maps a failed parameter back to its
  supplied argument, including reordered names and omitted defaults.
  The unchanged Mario target passed. Independent checks of the rendered
  diagnostic verified the receiver at 21:8 (54 bytes, previously 14:5)
  and the equivalent imported function argument at 21:29 (31 bytes,
  previously 8:159). Both retained the incompatible basis identities.
  All 1,656 syntax and type-checker tests passed with ignored tests included.
- [ ] Preserve the concrete record layout when projecting a generic identity
  call whose argument contains a trait-method result. A cross-module native
  fixture with `identity[T](value: T): T -> value` and
  `identity({message: source.read()}).message` passes checking but fails native
  lowering with `native_ir.field_layout: managed field message has no admitted
  layout`, after resolving the trait call's concrete result type. Keep this
  distinct from inferring the record as an argument to a generic consumer.
- [x] Preserve named/default arguments of imported public constructors.
  `Request(headers = [{"X-Value", "a"}])` previously lost its argument names
  before Core IR and attempted to cast the headers list to the first String
  parameter. Default type imports such as `std.http.{Request}` also acquired
  the parent module as their callable provider during import rewriting. Lowering
  now uses the resolved constructor provider before expanding arguments into
  declaration order. Verified 507 constructor-related tests, including an
  aliased import with reordered arguments and the full script-to-Core regression.
  The rebuilt compiler executes Turlo's in-memory request/filter/response tests.
- [x] Order named arguments for imported generic structs with implicit
  constructors. Passing `output` before `success` to Turlo's `JsonEndpoint`
  previously produced `native_ir.call_profile_missing`. Lowering now uses the
  provider's public field order. The reversed call runs in the endpoint test
  and 21 focused constructor and default argument tests passed.
- [ ] Align checked and native inference for closures passed to generic
  trait-constrained functions. In the tasks application, `protected_json(access,
  TaskInput, request, (editor, draft) -> create_response(writer, editor, draft))`
  passes `terlc check` but fails execution/build with
  `native_ir.generic_argument` for the callback's unresolved `Value` parameter.
  Explicit `[ProjectAccess, ProjectEditor, TaskInput, TaskDraft]` arguments
  execute successfully. Add a focused regression and resolve the inference
  discrepancy before removing those explicit arguments.
- [ ] Resolve imported Map fields consistently across application dependencies.
  In Turlo's providers example, change the type of `Settings.values` in
  `packages/flags/src/turlo_flags/Flags.terl` from `std.collections.Map[String, Bool]`
  to the imported `Map[String, Bool]`. Running `make test-providers` rejects
  `Settings(values = Map({"alerts", false}))` with expected `Map[Binary, Bool]`
  and actual `std.collections.Map[Binary, Bool]`. See `target/goal-turlo/providers1.log`.
- [ ] Preserve suspending expressions and concrete type arguments inside record fields.
  In `turlo_mail.Testing.inbox`, inlining `Process.current[Letter]()` into
  `Inbox { #recipient: ... }` fails with `native_ir.unsupported_application_function`.
  In `turlo_cache.Cache.forget`, inlining the list comprehension into the
  `#entries` field retains `CacheItem[T]` instead of `CacheItem[Int]` during
  lowering. Reproduce independently with `make test-providers` and compare
  with explicit local bindings. See `target/goal-turlo/providers2.log` and
  `target/goal-turlo/providers4.log`.
- [ ] Check nominal identity in imported generic comprehension helpers.
  Renaming Turlo's private `CacheItem[T]` to `Entry[T]` caused the iterator
  callback to receive an Int instead of a managed entry. Preserve the qualified
  identity even when a standard module exports the same short name. See
  `target/goal-turlo/providers3.log`.
- [ ] Investigate imported collection normalization in list comprehensions.
  The Turlo route script's `[route.method | route <- mounted]`, where `mounted`
  comes from `RouteSet.mount(Router()).routes()`, was rejected as
  `list comprehension source must be List or Iterable, found
  std.collections.List[std.http.Router.RouteInfo]`. Direct comparison against
  typed `RouteInfo` values works. Reduce this case and verify imported element
  discovery and collection normalization together.
  **December 14 validation.** A two-route script calling `Router.routes()`
  reproduced both the list diagnostic and a `Dynamic` element in checking
  and execution. Direct comparison passed. With the three pending list
  changes on tree `d60e5c0b232f6970e4a3e159c28cc4a35c4bcc98`, both scripts
  passed checking and execution. The compiler suites passed 215 and 164
  tests. Verify the original framework route script on the release tree.
- [x] Accept imported singleton atoms as constant parameter defaults.
  Fixed in `50de325ec`: default validation uses resolved singleton values while
  preserving runtime-parameter shadowing and constant/type restrictions. Seven
  new Rust regressions, related default/atom/constant tests, strict Clippy, and
  the original source check pass. Four execution tests cover 7/7 declarations,
  including renamed imports, aggregates and nominal constructors. See
  [singleton-default evidence](evidence/SINGLETON_DEFAULTS_2026-12-12.md).
- [ ] Resolve the checked/native disagreement for custom constructors returning
  record aliases. `type Wrapped = {value: Int}` with a literal-default constructor
  and `case Wrapped() { Wrapped(0) -> true; _ -> false }` passes typechecking but
  fails native lowering with `native_ir.constructor_pattern_identity`. The
  corrected constructor body returns `{value: value}` rather than recursively
  calling itself. The literal-default reproduction is independent of singleton
  imports; preserve it while determining the correct pattern contract. See
  [record projection evidence](evidence/ANONYMOUS_RECORD_PROJECTION_2026-12-12.md).
- [x] Retain concrete anonymous-record descriptors for native field projection.
  Fixed in `b03751ec3`: alias constructors, generic identity, scalar/reference
  fields and nested records execute. All 72 focused constructor/projection tests
  and strict compiler-library Clippy pass. Full candidate admission remains open.
- [ ] Resolve direct anonymous-record literal receiver inference:
  `({flag: true}).flag` currently fails with `native_ir.field_base`.
- [ ] Bound local full-suite process concurrency across phase and harness shards.
  Follow-up full admission of `459b4ff4` failed: twelve library shards passed,
  native HTTP execution exceeded its 60-second child deadline, and the shard
  executing the browser DOM compilation fixture exceeded 480 seconds. The
  unchanged HTTP pair passes serially in 48.849 seconds. Commit `abdfd09c`
  assigns those native-image fixtures to the integration partition without
  changing their deadlines or assertions. Commit `648a50d4` removes a redundant
  full syntax-tree copy exposed during DOM profiling; all 20 syntax-boundary
  tests and strict Clippy pass. DOM profiling also shows repeated standard-library
  interface parsing during JavaScript source linking. That timeout and the
  complete release latency gate remain open. See
  [HTTP fixture ownership](evidence/HTTP_NATIVE_TEST_OWNERSHIP_2026-12-12.md) and
  [parser envelope ownership](evidence/PARSER_ENVELOPE_OWNERSHIP_2026-12-12.md).
  Subsequent focused validation passes the DOM fixture and all 14 selected
  interface/script/serialization tests in 155.20 seconds with `33503f8f` and
  `117c85ee`. The former preserves positional argument slots in syntax JSON;
  the latter introduces bounded process-local source reuse in a separate crate.
  Seven cache tests and strict Clippy pass. This does not prove the full-suite
  concurrency or release timing gate. Full admission of exact candidate
  `117c85ee` passed all fourteen library shards (shard 12 completed in 214.732s),
  then failed during workspace integration builds with `No space left on
  device`. This is not a successful full admission. After archiving the shard
  reports and removing the inactive task-private integration build cache,
  admission was retried with 7.1 GiB available and the hook build cache retained.
  Evidence: `target/compiler-push-2026-12-12/candidate-twenty-six-admission.json`,
  `candidate-twenty-six-before-disk-retry/` and
  `candidate-twenty-six-retry-admission.log`. The failed run lasted 1,925.807s;
  sampling observed one `rustc` at 8,201,691,136 bytes RSS. Both exceed the
  ordinary-validation latency and release memory ceilings. Sampling started
  after bootstrap; descendant RSS sums may count shared pages more than once
  and are not unique-memory measurements. Full failed-run metrics and caveats:
  `candidate-twenty-six-failed-run-metrics.json`. The retry explicitly sets
  `CARGO_BUILD_JOBS=2`; it is not evidence that the resource gate now passes. See
  [syntax serialization](evidence/POSITIONAL_SYNTAX_SERIALIZATION_2026-12-12.md)
  and [bounded source reuse](evidence/BOUNDED_SOURCE_REUSE_2026-12-12.md).
  The retry reached workspace integration execution and passed 38 tests, but
  three AOT tests failed because their shared fixture omitted explicit imports
  for `Map`, `Set` and `Bytes`. Local commit `c80d616` adds those imports; all
  three exact failing tests then pass in 31.59s. See
  [direct-AOT fixture evidence](evidence/DIRECT_AOT_IMPORTS_2026-12-12.md).
  Combined candidate `fecfaebe` underwent full admission with two Cargo jobs;
  logs and exact-tree metadata are under
  `target/compiler-push-2026-12-12/candidate-twenty-nine-admission.*`. That run
  is terminal and failed for storage exhaustion, not a semantic assertion: the
  workspace integration binary passed 37 of 41 tests, while four direct-AOT
  packaging tests could not copy the VM runtime and reported `No space left on
  device`. The host had about 833 MiB free after failure and the shared target
  tree occupied about 95 GiB. This is not successful candidate admission; retry
  only after inactive build outputs have been reclaimed without deleting active
  session artifacts.
  The 2026-12-12 admission run reached nearly 100 simultaneous test processes on
  24 logical CPUs and encountered disk exhaustion. Preserve every admitted test
  and failure gate while measuring bounded scheduling. The failed run is retained
  in `target/compiler-push-2026-12-12/candidate-fourteen-admission.log`; it does not
  certify the newer candidate. Commit `c43ef91ed` limits local shard owners using
  the orchestrator's canonical process width (three on the 24-CPU host); 295 unit
  tests, hook regressions and strict Clippy pass. Full resource/timing validation
  remains open. See [concurrency evidence](evidence/LOCAL_SHARD_CONCURRENCY_2026-12-12.md).
  Integration validation also repaired a stale parser-policy fixture in
  `11ed68899` and a parallel closeout dependency in `b8def68fa`; all 105
  orchestrator integration tests now pass. See
  [closeout ordering evidence](evidence/RELEASE_CLOSEOUT_ORDERING_2026-12-12.md).
- [x] Lower the declared `Timer.sleep()` receiver to the same VM operation as
  `Process.sleep(timer)`. Preserve the Timer identity through descriptor
  construction and resolve only the exact standard Timer receiver. Validation
  (2026-12-12): 38 receiver/intrinsic regressions pass; temporary, named, and
  module-qualified timer calls all execute in the VM (3 tests, 8.57 seconds,
  151,016 KiB peak RSS). Evidence: `target/roadmap-0.0.11-timer-receiver/`.
  Published separately as `19e09a039`; the permanent
  `tests/language/TimerReceiverTest.terl` regression also passes all three tests.
  The warm source check takes 2.99 seconds and 144,596 KiB peak RSS; these
  fixture measurements do not close the broader release performance gates.
- [ ] Preserve receiver types through route-declaration comprehensions for
  native overload selection. Concurrent `Route.prefixed` and
  `RouteSet.prefixed` methods passed checking but the route-composition script
  failed with `native_ir.overload_ambiguous` for `turlo.Routes.prefixed/2`
  and argument types `unsupported,String`. The framework now exposes prefixing
  on individual routes and grouping on route sets; retain a compiler regression
  for the two-receiver case before considering this resolved.
- [x] Accept function-valued call expressions consistently as higher-order
  arguments. Private helper specialization now retains checked computed
  callbacks as values, evaluating each argument once before helper execution.
  Direct `Store.writer(...)` expressions replace the tasks application's
  temporary-variable workarounds in startup, offline routing, and OpenAPI.
  Verified 12 higher-order tests (including factory evaluation count),
  18 closure-conversion tests, ten managed-callback tests, application build,
  composition, both CLI exports, packaged startup, and the HTTP contract.
- [x] Preserve zero-argument callback arguments captured by returned records.
  Private-helper callback-use analysis now retains invocations inside
  closures as owned captures and respects lexical shadowing. The returned-record
  regression executes named and lambda providers with isolated results; all 14
  higher-order, 18 closure-conversion, and 16 static-callable tests pass.
  The rebuilt compiler executes a Terlan script which previously failed with
  `native_ir.function_value_escape` for `access`. The tasks server build and
  isolated application composition script also pass. The tasks route builder
  continues to capture configuration values directly.
- [ ] Complete server parity for nested higher-order helpers returning callable
  records. Extracting `handle` from a private helper's returned record and then
  capturing it in an HTTP handler still fails with `native_ir.closure_capture`
  (`handle` is not a typed lexical value). Simple direct provider capture builds
  successfully. Preserve the projected field type through helper specialization.
- [ ] Propagate callable field contracts into constructor-call arguments.
  `Endpoint(handle = () -> access())` fails native application lowering, while
  `Endpoint {handle: (() -> access())}` executes successfully. Verify both forms
  with named and lambda providers before declaring constructor parity.
- [ ] Preserve tagged tuple payload types in a generic receiver's filtered
  comprehension. In Turlo's `Service[T].restart_history`, extracting
  `let id = case service.#child { ChildSpec(value, _, _, _, _, _, _) -> value };`
  before `Ok([event | event <- snapshot.restart_history, event.child_id == id])`
  fails with `native_ir.closure_capture` for `id` during `terlc test`.
  The explicit `events_for(id: Int, events: List[RestartEvent])` helper works.
  Reproduce with the two-child replacement test before removing the helper.
- [ ] Retain handler types nested inside generic return records. The generated
  Turlo application with `Services { name: String, routes: RouteSet }` and
  `Signature("Show the application name").flag("json").handler(about)`
  checked but failed native build and command dispatch. The diagnostic
  `native_ir.structural_registry_field` on `Result[App[Services], Error]`
  included a nested `Route.handler` represented as `Named(Handler)`. Writing
  `(Request) -> Response` in the field and constructor signatures restored
  native CLI execution. Verify
  through application build and command execution. Also cover destructuring
  a case expression returning `{String, List[String]}` inside a recursive
  parser. The inline form in `turlo.Commands.read` hit `native_ir.control_prefix`
  while an explicitly typed `split_option` passed.
- [ ] Preserve callback captures when specializing trait methods for native
  applications. In Turlo's `Resources.terl`, putting the comprehension from
  `matching` directly inside `Resource.filter` lost the local `name` and
  moving the comprehension from `protected_routes` inside the `ResourceRoutes`
  implementation lost `filters` (`native_ir.closure_capture`). A local lambda
  for dispatch passed to `Route` also failed with `native_ir.function_value_target`.
  A lambda stored directly inside an admission record in a list concatenation
  failed with `native_ir.unsupported_application_function`. Cover each form
  with a minimal compiler regression and rerun Turlo's `tests/Resources.terls`
  and the two-resource PostgreSQL consumer.
- [ ] Investigate native lowering of a private generic struct containing a
  callback in a list. In Turlo's `Application.terl`, replacing the structural
  `Command[S]` alias with `struct Command[S] { name: String, invoke: (S, List[String]) -> Result[Int, Error] }.`
  and constructing `Command { name: name, invoke: invoke }` before
  `plan.#commands.concat([entry])` produced a ManagedRef mismatch in
  `native_ir.collection_value` during the bootstrap test. Verify both forms
  with `make test-bootstrap` in Turlo.
  **December 14 reproduction.** On tree `d6d2e87af` both reduced programs
  passed source checking. Both append a command, filter the list by name,
  bind the sole entry, and invoke the callback using the supplied state.
  In the nominal form the append expected the layout of the declaration
  while the entry had the identity of its application. The structural
  alias failed separately with `native_ir.dynamic_call_type` after
  `let action = entry.invoke`. The first nominal candidate also exposed
  an empty list retaining `Action[S]` in a specialized `Plan[Int]`.
  **December 14 candidate.** Tree `c89109ccd4e7e2c3e3725bdca448fe4278a833b6`
  passed 96 focused and 162 related tests. The reduced nominal form now
  creates an empty plan, appends and invokes the callback, and returns
  `Ok(42)` with both cold and warm caches. The reduced alias still fails
  at the indirect call. On the original development compiler the full
  alias bootstrap passed all four scripts in 4m42.87s, while the nominal
  form reproduced the collection mismatch. Repeat both full variants
  with the candidate and the same framework sources.
  **December 14 follow-up.** Tree `2f25a69130c0ade4f8875b25fbb2ea16e569ea4b`
  preserved the expected function type in a structural record. Both
  reduced variants invoked the callback and returned `Ok(42)` with cold
  and warm caches. The compiler suites passed 100 and 164 tests. Both
  bootstrap variants stopped earlier in the framework at a qualified
  list comprehension in `Eager.terl`. Including the list changes advanced
  both to unresolved HMAC functions in `Links.terl`.
  **Full framework check.** On combined development tree
  `2312f4e8c58bdff0bac4267658ec3192eac2aa93`, `make test-bootstrap` passed
  all four scripts with both the nominal `struct Command[S]` and the
  original structural alias. Repeat both forms on the release candidate.
- [ ] Specialize generic trait providers and captured local functions in
  factory state builders. In Turlo, implementing `ValueFactory[Factory[T], T]`
  for `Factory[T]` and passing a `Factory[String]` to `FactoryBatch.create`
  produced `native_ir.generic_unification` between the named and applied
  factory types. Mixing it with the concrete `Names` provider in the same
  script also conflated their specializations. Returning a state closure
  that captures `let row = factory.#row` produced `native_ir.closure_capture`.
  Exercise both providers and preserve the original definition after applying
  a state. Turlo currently stores ordered transformations explicitly.
  Another reproducer is Turlo's `EventTesting.matches[T]`. Bind
  `let project = recorder.#project` and replace `lines(recorder, expected)`
  with `String.join([project(item).to_string() + "\n" | item <- expected], "")`.
  The generated consumer passes `terlc check scripts/Features.terls`, then
  `make test-features-db` fails with `native_ir.closure_capture` for
  `project` during lowering. The recursive implementation avoids this capture.
- [ ] Preserve skipped default arguments on imported receiver calls during
  native lowering. In Turlo's `tests/SchemaBuilder.terls`, replace only
  `.integer("count", false, Some(4))` with `.integer("count", initial = Some(4))`.
  The explicit call passes. The named call produces `native_ir.cast_collection`
  for target `Bool` inside `native_ir.call_profile_missing`. Verify that
  the default nullable flag remains false and the SQL contains `DEFAULT 4`.
  **December 14 validation.** Tree `d6d2e87af` reproduced the reported
  failure with only Turlo's unchanged Schema module and the one-line
  test edit. A renamed provider also rejected named arguments during
  type checking. Tree `9210cb4864447769f11c2fadba5aa924dc828804`
  passed 42 focused and 298 related tests. Both the explicit and named
  scripts passed cold and warm, including `bigint NOT NULL DEFAULT 4`.
  An independent native test through a renamed import verified two
  omitted slots, a trailing default and reversed named arguments.
  The full Turlo checkout also imports a later `Router.on_shutdown`
  method absent from this build. Repeat both scripts with that provider
  and the rest of the framework present.
  **Integration progress.** Including the router exposed a qualified
  list comprehension in `Eager.terl`. Tree `d60e5c0b232f6970e4a3e159c28cc4a35c4bcc98`
  cleared that diagnostic. Both variants then stopped in `Links.terl`
  because the tested standard library lacked the two HMAC functions.
  Adding the pending crypto modules on tree
  `acee9230283c49940815a3ba54b9a71c210bb5fa` passed 20 native crypto
  tests. Both schema and both bootstrap variants then reached the
  `InvalidPage` union pattern in `Pagination.terl`. This isolated build
  omitted the existing nominal coverage and field binding fixes.
  **Full framework check.** On the combined development tree
  `2312f4e8c58bdff0bac4267658ec3192eac2aa93`, both runs of
  `make test-schema` passed. Replacing `.integer("count", false, Some(4))`
  with `.integer("count", initial = Some(4))` preserved the assertion for
  `ADD "count" bigint NOT NULL DEFAULT 4`. Repeat on the release candidate
  because this build also included pending standard library changes.
- [ ] Resolve overloaded receiver methods with contextual Option arguments.
  In Turlo's generated inventory app, give `NewProduct.with_description`
  and `ProductChange.set_description` the same method name and update the
  call sites in `scripts/VerifyModels.terls`. The call on a change with
  `Some("Sam's bolt")` fails with `native_ir.overload_no_match` for
  `Named(inventory.Product.ProductChange),Named(Some)`. Distinct names run.
  Cover both Some and None with both receiver types.
  The same failure occurred in inventory with `NewAnnotation.with_product(Some("same"))`
  and `AnnotationQuery.with_product(matching)`. The generator now names
  optional insert setters for related keys `with_product_key` and similar.
  **December 14 reproduction.** The isolated native test on tree
  `40b10875f687fec94683c3ed4889a40fba8fa5dd` passed with `None` on both
  receiver types. With `Some("one")` it passed source checking and failed
  overload selection. The checked call retained `std.core.Option.Some`
  and its string argument. Overload selection saw only `Named(Some)`.
  A user-defined `Setting[T] = Cleared | Assigned[T]` reproduced the same
  failure with `Named(Assigned)`. Test both constructors and reject payloads
  of the wrong type.
  **December 14 candidate.** Tree `a1a07395522ec886aaca02520e5e6a75d5fd3f16`
  passed 41 overload tests, including both receiver owners with a custom
  generic variant and checks for missing, conflicting and unrelated type
  evidence. A broader run passed 234 tests. The native tests with both
  receiver types passed cold and warm for `Some`, `None` and `Assigned`.
  The overload trace retained `Apply(std.core.Option.Some;String)`
  on both receivers. Both runs with `Some(42)` rejected the integer at
  the argument span. In a copy of inventory, only the setter declaration
  and two calls in `VerifyModels.terls` changed. Development compiler
  `94f6bd4de2e1` (SHA-256 prefix) accepted the script and then failed
  native overload selection on `NewProduct` and `Named(Some)`. The first
  failing receiver can therefore differ from the original report. Run
  the candidate against a disposable database to verify both owners.
  **Integration progress.** The overloaded inventory script passed
  checking on tree `d60e5c0b232f6970e4a3e159c28cc4a35c4bcc98`. The migration
  command stopped on the missing `std.crypto.Password` module before
  the database assertions could run.
  **December 14 database verification.** On combined development tree
  `2312f4e8c58bdff0bac4267658ec3192eac2aa93`, the overloaded inventory
  passed checking, migration, schema snapshot comparison and fixture
  loading against disposable PostgreSQL 18. `VerifyModels.terls` passed
  in 274.41 s with 619,896 KiB peak RSS, including scoped CRUD, session
  edits and rollback. The VM executing the local capability worker needs
  `postgres-libpq` enabled. Enabling it only on the standalone worker
  left migration unable to open the database. Repeat on the release tree.
- [x] Preserve the generic record type inside a result passed to another
  generic function. Both stages of native argument inference now restore
  applied record types before binding generic parameters in union arms.
  The new `generic_record_inside_result_keeps_its_nominal_arguments` test
  reproduced the failure and passed with the other 61 specialization tests.
  On the rebuilt compiler, Turlo's `tests/Records.terls` passes with both
  `for_commit(saved)` and `for_commit[Loaded[String, String]](saved)`,
  including a separate driver error check. See `target/goal-turlo/record-union-fixed.log`
  and `target/goal-turlo/record-union-test-records.log`.
- [ ] Resolve a model module's loaded-record alias during generic trait
  conformance. In the generated `inventory.Product` module, substituting
  `ProductRecord` for `Loaded[ProductKey, Product]` in the return types of
  `update_record` and `delete_record` fails type checking even though the
  alias denotes that exact instantiation. The explicit return types pass.
  Evidence in `target/goal-turlo/trace-restarts2.log` and `trace-restarts3.log`.
- [x] Preserve branch-produced locals captured by returned handlers and closures.
  Closure lifting now infers homogeneous `case` results using each branch's
  pattern bindings, without leaking shadowed outer types. Closure-producing
  functions route preceding structured expressions through the existing case
  lowerer rather than the scalar fast path. The startup regression passes in
  its original form without a typed helper. Verified three inference tests,
  18 closure-conversion tests (including optional-value captures across yields),
  ten managed-callback tests, seven router tests, and direct Terlan script
  execution with distinct and missing optional values. Compiler and runtime
  binaries have been rebuilt. The tasks application build, packaged startup
  profile checks, and configured HTTP contract also pass with the final compiler.
- [x] Separate offline HTTP route discovery from runtime application
  configuration. Optional `configure_router(environment: Map[String, String])`
  receives a Unicode environment snapshot once per trusted served generation.
  Build prewarming evaluates only `router/0`; serving initializes configuration
  before dispatch and caches either its admitted router or its error. Admission
  verifies route order, methods, paths, endpoint kinds, and fallback presence,
  and rejects capability, receive, and timer waits. Seven source-router tests
  pass, including snapshot isolation and rejected route drift/ambient reads.
  The tasks app builds with credentials absent and trusted capabilities disabled;
  composition, offline CLI, startup profile, and all three HTTP credential tests
  pass. Request handlers now capture typed settings and a narrow writer;
  actor-owned database handles remain outside startup. A fresh PostgreSQL
  run passes task creation, rollback, outbox consumption/replay, and bound reads
  through the startup-captured writer.
- [ ] Lower exhaustive products of receiver-returned options, branch-local
  options, and valid recursive union constructors without semantic-ID drift,
  scalar/native-profile failure, or compiler stack overflow.
  **December 14 variant checks.** The direct `Some[Reading]` return
  on tree `477b0e0b2b0cf6681b2fd35c315c3525e17c9aa5` constructs the
  selected Option layout, but both branches of an `if` in the same
  test still construct tuples. The native invocation returned status 5.
  Check direct, conditional and case returns together. The original
  cross-package probe still failed five of six executions after the
  trait-input change alone on `59288762613d30fd1124c4d26080475111078dec`.
  Its narrow, tuple and wide native dumps each matched their respective
  pre-change controls byte for byte.
  On `c7cbddc7c2ffa3f19805a5c146e0d97641dc3562` the native object test
  passed for direct, `if` and `case` returns. All three focused and
  588 related tests passed. All six cross-package probes ran, including
  the five that had previously failed. The wrong payload still failed
  source checking. A separate provider with its own tags
  `probe_missing` and `probe_present` ran only with the full union
  return annotation. The narrow, tuple and direct-call variants all
  passed checking but stopped at runtime with `if_clause`.
- [ ] Require full coverage of an exact constructor even when its payload
  has an open type. In a local debug build, matching `Some[Reading]` with
  only `Some(item) where item.number > 0` passed checking. A nonpositive
  reading has no matching arm. An unguarded `Some(item)` must suffice
  for the exact type, while `Option[Reading]` must still account for
  `None`. Keep scalar-literal and finite Boolean payload checks.
- [ ] Check exhaustiveness of enum cases nested in Option payloads.
  December 15, Mario Hull §21.8, local debug `a7825e18d8aa`.
  `../terlan/terlan/target/debug/terlc check target/HullNestedSide.terls`
  reports missing `(some, Side)` for this complete match.

  ```terlan
  import std.core.Option.{None,Option,Some}.
  type Side: Int = CALL = 1 | PUT = 2.
  value(x: Option[Side]): Int ->
      case x {
          Some(Side.CALL) -> 1;
          Some(Side.PUT) -> 2;
          None -> 0
      }.
  assert(value(Some(Side.CALL)) == 1);
  Unit.
  ```

  The same diagnostic occurs with imported `OptionRight` in
  `trading.pricing.option.numerical.Difference.exercise`. Match
  `Some(side)` then branch on `side` as a workaround. Cover local
  and imported enums. Omitting PUT or None must still fail checking.
- [x] Preserve named constructor patterns for tuples whose tag is an atom alias.
  Resolve tuple tags in their provider scope and preserve alias constructor
  coverage through interface serialization. A compatible union elsewhere in
  the interface graph no longer widens an already valid match and invents
  uncovered variants. Given `pub type MissingField.` and
  `pub type FieldDetail = {MissingField, field: String}.`, both
  `FieldDetail(name)` and `{MissingField, name}` return `"title"` in native
  execution, including when an unimported compatible union is present.
- [x] Distinguish a bare atom from a tuple with the same tag in a public union.
  `pub type Problem = MissingField | FieldDetail.` retains separate checked
  discriminants and distinct ABI variant names. Structural layouts select
  payloads by checked member position, not tag lookup. Native regressions
  exercise both union orders, both pattern orders, and record storage; CLI
  tests also pass VM image validation without relaxing its uniqueness rules.
- [x] Keep scalar literal payload patterns refutable during finite-union coverage.
  A match covering `MissingField` and only `FieldDetail("title")` is rejected
  as non-exhaustive; `FieldDetail(name)` covers the tuple member. Regression
  checks include integer, float, string, and open-atom literals, covering
  wildcards, and imported alias interface round trips.
  Validation (2026-12-12): 1,223 compiler tests pass, with one pre-existing
  release-scale std collection sweep intentionally ignored; the VM layout
  registry validation regression also passes. The combined CLI project passes
  `terlc check` and both native tests, while the incomplete match fails with
  `missing: FieldDetail`. CLI evidence is under
  `target/roadmap-0.0.11-tagged-patterns-verified/`; compiler regression logs
  are under `target/roadmap-0.0.11-tagged-patterns/`.
- [ ] Treat receiver-provider imports as used when method resolution consumes
  them.
- [x] Make a type import admit its provider's receiver and static operation
  namespace while keeping unqualified calls behind explicit function imports
  and constructors behind explicit value imports.
- [x] Include type providers and transitively imported non-test support
  modules in focused test compilation without adding test roots to package
  coverage ownership.
- [x] Preserve declared generic parameter order across source and package
  interfaces, including explicit type arguments whose result parameters do not
  occur in value arguments.
- [x] Refine output-only generic parameters from imported trait implementations
  during source inference and native specialization.
- [ ] Admit domain-neutral regressions for every item above before marking the
  corresponding compiler fix complete.

`Int.checked_mul_div` now computes through a signed 128-bit native intermediate,
truncates division toward zero, and returns `None` for zero divisors or final
results outside `Int`. Native ABI, Core intrinsic, bootstrap/direct JavaScript,
and 100% standard-library declaration coverage exercise signed, truncating,
widened, zero-divisor, and boundary-overflow cases.

Type import resolution now binds the local type name to its defining module,
including selected aliases, so both receiver calls and `Type.operation(...)`
calls share one import contract. Focused test context derives the active test
source root from its declared module identity and traverses type-only and
ordinary imports from that root. Explicit non-test support paths are admitted
as compilation roots in the same project without becoming runnable tests or
coverage owners. Domain-neutral positive, negative, provider-retention,
closure, and executable support-module regressions cover the contract.

Function schemes now retain generic variable identities in declaration order
instead of reconstructing order from first value use. Imported conformance
heads participate in output refinement, and NativeIR treats unresolved caller
parameters as unknown while matching a known generic provider. The exported
order fixture, four imported generic-trait execution fixtures, and focused Rust
regressions pass with inferred and explicit calls.

Generic specialization now carries evaluated receiver-result types through
let bindings instead of substituting the receiver operation itself. The
domain-neutral native regressions cover a projected generic field followed by
two receiver calls, an imported trait result passed into an applied generic
record, and an imported generic output whose receiver provider is resolved in
another module.

The compiler hook now activates one exact `validation-union` candidate before
source contracts and reuses it for every focused `terlan` Rust-test lane.
Clippy remains a release/CI contract instead of compiling the compiler graph a
second time during pre-commit. Hook contract tests enforce candidate-first
ordering and reject duplicate pre-commit Clippy builds.

Compiler timing and progress diagnostics now sample `/proc/self/status` once
per emitted boundary and report both `VmRSS` and `VmHWM` in MiB. Missing host
measurements are explicit `unknown` values rather than zeroes, and the
sampling path is inactive unless timings or the bounded planning heartbeat are
enabled. This attributes memory growth to the same frontend, type-checking,
closure, NativeIR, object-unit, linking, and test phases that report elapsed
time.

Native planning diagnostics report the reachable declaration and provider
inventory before image construction, environment and Cargo helper reuse,
generated and cache-hit object-unit counts, and verified rooted-image hits or
attributed misses. Exact formatter and behavior regressions keep every event
bounded and machine-readable. These events distinguish an intentionally broad
closure from failed cache reuse before a long native plan completes.

### VM concurrency and task execution

Apply Go's scheduling and task ergonomics to the existing Terlan actor
runtime. Preserve the [multicore contract](../runtime/TVM_MULTICORE_CONCURRENCY_CONTRACT.md),
actor-local heaps, typed mailboxes and [supervision](../runtime/VM_SOURCE_SUPERVISION.md).
Keep one execution owner per actor. Use ordinary Terlan calls and receivers.
This work introduces no `go` keyword, shared mutable application memory,
application mutexes, second channel API or global collector.

- [ ] **Generalize scheduling first.** Extend the bounded work-stealing
  policy used by generated HTTP handlers to ordinary VM execution. Let
  idle schedulers take runnable actors from busy peers. Exercise skewed
  queues, actor migration, cancellation and simultaneous wakeups with one
  and multiple schedulers. Verify exclusive ownership, per-sender order,
  bounded starvation and deterministic single-scheduler execution.
- [ ] **Park actors during I/O.** Route socket readiness, timers and
  native completions through the VM's wakeup mechanism. Race completion
  against timeout, cancellation and actor exit. Verify one resumption,
  rejection of stale completions, resource cleanup and continued progress
  of unrelated actors while a connection is stalled.
- [ ] **Bound parallel CPU work.** Provide a worker pool for independent
  jobs with explicit concurrency and queue limits. Test backpressure,
  cancellation and worker failure under saturation. Compare serial and
  parallel Mario strategy evaluations, independent backtests and feature
  calculations on identical inputs. Require identical results in stable
  input order. Keep dependent portfolio transitions sequential.
- [ ] **Simplify `std.vm.Task`.** Build on VM processes to start typed
  work, await a result, set a deadline and cancel a task. Keep this
  distinct from the portable `std.core.Task` target contract. Test
  success, typed failure, child exit, timeout, late replies and parent
  shutdown. Verify that unrelated mailbox messages survive and that
  children, monitors and timers are released. Validate the API through
  compiled Terlan programs before fixing its public signatures.
- [ ] **Measure scheduling and blocking.** Record queue depth, runnable
  wait percentiles, steals, idle time, blocking causes, allocation and
  collection costs. Correlate events by actor and scheduler in a bounded
  trace. Compare tracing enabled and disabled on the same workload.
  Record elapsed time, CPU time, peak RSS and managed heap usage separately.

Run these checks on the pinned candidate and record the scheduler count,
worker limits, input hashes and serial baseline. Parallel throughput is a
separate measure. The packaged single-model SPY replay must still finish
within 900 seconds under the 256 MiB managed heap limit and match all 62
reference fields and the economics checks.

## P11-4: Certified callables and ownership

These contracts are part of 0.0.11. They are compiler semantics exposed by a
small standard type vocabulary, not runtime wrappers, annotations, user-owned
hashes, or a computation monad.

- [ ] Add the unforgeable `Certified[Value, EvidenceSet]` representation.
  Certification operations are compiler-only evidence conversions: they have
  no public constructor or runtime implementation, are erased when the fact is
  proof-only, and survive interfaces, generics, and lowering. LSP and generated
  documentation identify them as compile-time-only.
- [ ] Canonicalize evidence sets so ordering and duplicate evidence do not
  affect type identity. Convenience aliases such as `Terminating[F]` and
  `Partitioned[F]` denote single-evidence certified values.
- [ ] Add `Terminating[F]` with distinct `proven_terminating`,
  `proven_nonterminating`, and `termination_unproven` analysis outcomes. Only
  proven termination admits certification; persistent actors use separate
  productivity evidence.
- [ ] Add `Partitioned[F]` without changing ordinary ordered-clause semantics.
  Certification proves coverage and disjointness only for the supported
  decidable pattern and guard subset, and distinguishes overlap, incomplete
  coverage, redundant clauses, and insufficient evidence.
- [ ] Make latent effects part of callable identity:
  `Callable[Arguments, Return, Effects]`. Passing, storing, or returning a
  callable performs no effect. Invoking it contributes its canonical effect
  row to the enclosing callable. Return types remain ordinary values.
- [ ] Infer effect rows through the call graph and interfaces, including
  higher-order effect polymorphism. A collection `map` returns a collection;
  its callable effect row includes the callback row. There is no
  `Effectful[...]` return wrapper and no `certify_effects` operation.
- [ ] Keep effect rows and capabilities independent. Rows describe what an
  invocation may do; opaque capability arguments authorize operations. Effect
  admission uses normalized set/subset semantics rather than union-value
  semantics.
- [ ] Add affine ownership as a compiler kind surfaced by `Affine[T]`.
  Trusted constructors mint affine values directly; unrestricted values cannot
  be converted after creation. Enforce at-most-once use through bindings,
  fields, patterns, options/results, collections, captures, actor messages,
  error paths, and native boundaries.
- [ ] Add affine state-indexed sessions. Every consuming operation returns
  exactly one successor endpoint. Sending distinguishes `Sent`, proven
  `NotSent`, and `DeliveryUnknown`; only proven non-delivery returns the
  retryable prior state, while uncertainty enters `ReconciliationRequired`.
- [ ] Add static, symbolic, existential, and dynamic tensor shapes. External
  tensors begin dynamic and use a checked receiver conversion to retain a
  static shape after one boundary. Matmul, broadcasting, and reshape consume
  compiler-owned dimension and element-count evidence.
- [ ] Add trusted implementation admission bound to canonical declaration,
  package/version, compiler artifact, target/features, interface, and model
  artifact identities. Changing any bound identity invalidates admission
  automatically; user-maintained proof hashes do not participate.
- [ ] Give every new analysis and representation domain-neutral positive and
  negative regressions with exact 100% declaration/branch coverage, package
  interface round trips, generic propagation, and native execution where the
  evidence has runtime significance.

Implementation order is fixed: certified values and callable representation;
termination; partitions; affine ownership; effect rows and capabilities;
sessions; tensor shapes; trusted implementation admission. A later layer may
not emulate a missing earlier layer with an ordinary generic wrapper.

## P11-5: Predictable publication

Release reliability is a primary 0.0.11 outcome. A publication attempt must be
the execution of a previously inspectable local plan, not a discovery process
whose decisive checks first appear late in CI.

- [ ] Pin every running compiler command to one immutable toolchain generation.
  A focused Mario native test started with `terlc` artifact
  `5de37fd9a2f439b7e89f418de1e408e60340ed4f66302fcc6f70159ea90ef112`.
  During the same 7:40.89 command, an adjacent build replaced `terlc`,
  `terlan-vm`, and `terlan-native-worker` in place with artifacts
  `0edb3617a82810df9df1e6af7e8ffdc435d5ce3c1607ed3924348d08405782d7`,
  `d1d52b0086dbf421a8953da5c1983de2db786c3c364da47274d92bbc1143171a`,
  and `ff176af2f705042f67d40fbd18c49273d9e6dcb7360a03c4ae88e875c0c7818d`.
  Native preparation completed far enough to retain generated object files and
  a manifest, but execution then failed before the test assertion with
  `execution_shard.launch: No such file or directory`. Publish companion tools
  into a content-addressed or generation-versioned directory and atomically
  switch only future invocations; a running command must resolve its VM,
  worker, linker inputs, and execution shards from its original generation.
  Add a regression that publishes a second generation concurrently with a
  long-running native test and proves the active command executes entirely
  against the first generation. Evidence is retained at
  `target/roadmap-0.0.11-mario/backtest-fill-fee-toolchain-generation-race.log`.
  Repeating the identical semantic test after the three companion artifacts
  stopped changing passed its assertion in 4:21.52; pre- and post-command
  mtimes and SHA-256 identities are identical in
  `target/roadmap-0.0.11-mario/backtest-fill-fee-semantic-test-stable-toolchain.log`.
  This isolates generation mutation from the Mario accounting behavior rather
  than treating the earlier launch failure as a flaky test.
  A subsequent 16-test coverage command also observed all three paths change
  from the first generation to a third generation while it was running. That
  command happened to pass, which does not establish safety: the caller cannot
  know whether each companion was opened before or after replacement, and two
  executions crossing the same mutable publication boundary have now produced
  different launch outcomes. The pre/post identities and passing result are in
  `target/roadmap-0.0.11-mario/backtest-runner-coverage-after-fee-regression.log`.
- [ ] Generate one deterministic candidate plan from the exact commit,
  toolchain, target, features, manifests, and reachable inputs. Local
  validation and CI execute that same plan.
- [ ] Order candidate-sensitive contracts before broad platform validation so
  source, interface, dependency, generated-output, and packaging drift fails
  before expensive compilation.
  The `bbfd6893a` retry completed all Rust validation but failed after 880.98s
  because a proof owner still named the removed `lalrpop-parser-parity-check`.
  Commit `baf74ed7c` binds the owner and parser-shape Make prerequisite to
  `generated-parser-contract-check`, removing the orphan phony gate.
  Commit `aa2af0753` moves proof evidence ahead of broad Rust work, with one
  successful preflight per immutable attempt. The full hook regression script
  passes, including failure-before-Rust ordering, unsuccessful-result rejection
  and successful-result reuse; proof runtime checks still follow their Rust
  owners. Full candidate admission remains pending. Evidence:
  `target/compiler-push-2026-12-12/candidate-forty-two-retry-failure-evidence.json`,
  `parser-proof-owner-fixed.log` and `early-proof-preflight-tests.log`.
- [ ] Cache successful steps by their complete declared inputs and outputs.
  Reuse is allowed only after validating that identity; unchanged successful
  work is not rerun later in the same publication or remotely.
- [ ] Give every step one owner. The plan rejects duplicate compilation,
  download, formatting, test, report-generation, packaging, and artifact
  validation work rather than merely reporting it.
  Confirmed local duplication: candidate `fecfaebe` ran 61 early union-profile
  Rust owner invocations covering 848 distinct passing tests (153.85 seconds
  of reported libtest wall time), then selected the canonical library and
  integration partitions containing those tests again. The early focused
  results are not inputs to canonical phase ownership. The PostgreSQL-only
  profile is excluded from this count. Preserve fail-fast ordering and every
  test while admitting focused work into the same exact-input ownership plan;
  never skip tests solely from an unverified list of filters. Validate overlap,
  stale identities, feature/environment differences, ignored-test ownership,
  missing results, and first-failure propagation. Audit and exact owner/test
  names: `target/compiler-push-2026-12-12/focused-rust-replay-audit.json`.
  The reported sum excludes Cargo startup and does not establish achievable
  end-to-end savings.

  On 14 December a local workspace run prepared the Rust library and then
  each of 14 shard owners called Cargo again. The orchestrator's prepared
  declaration matched all 14 reports. Replaying shard 1 with that declaration
  made zero direct Cargo launches, down from one. It selected the same tests
  and produced the same receipt key with 571 passed and one ignored. An
  altered temporary directory failed metadata admission. The local hook
  regression suite passed, including missing and failed preparation, failure
  propagation and receipt checks.

  **December 14, complete local shard audit.** On tree
  `77bd7dd22d568d0dca3c38102995c1c3a67cc229` all 14 owners restored
  harness `031850c515df` for source inventory `bfa00c24ce8d`. Each owner
  recorded zero direct Cargo launches. The 14 selection file digests
  matched their reports. Their disjoint selections passed 8,000 tests
  with 12 ignored. The workspace runner reused all 14 exact receipts.
  Including one phase contract and 1,135 integration tests, every one of
  the 9,136 ordinary compiled names passed exactly once. Nine explicitly
  selected ignored tests also passed. Owner elapsed times ranged from
  51.22 to 186.22 seconds under concurrent validation. The workspace
  report passed in 426.99 seconds with three direct Cargo launches,
  including 274.20 seconds in workspace integration. Full pre-commit
  admission for `e2b4f2e6b` passed in 1,561.45 seconds (hook log creation
  to final write), exceeding the 15-minute ceiling by 661.45 seconds.
  [Compiler CI](https://github.com/terlan-lang/terlan/actions/runs/49289936161)
  and [Docs CI](https://github.com/terlan-lang/terlan/actions/runs/49289936102)
  passed on the following evidence commit `79c188cfb`. The previous
  [compiler run](https://github.com/terlan-lang/terlan/actions/runs/49289656771)
  was cancelled and [CodeQL](https://github.com/terlan-lang/terlan/actions/runs/49289656821)
  passed on `e2b4f2e6b`.
  **Second owner audit.** Commit `0153aa61c` added two provider summary
  tests and retained every previously compiled test name. All 14 owners
  used harness `f955d1c0000b` and source inventory `febf9f354316` with
  zero direct Cargo launches. Their 8,002 passes and 12 ignored cases
  were disjoint. The workspace runner reused all 14 verified selections.
  The 9,138 ordinary tests and nine separately selected ignored tests each
  passed once. The slowest owner took 174.57 seconds. The workspace phase
  took 439.41 seconds, including 268.47 seconds for workspace integration.
  The full hook passed in 1,441.39 seconds by the same log timing method.
  This remains 541.39 seconds above the hard ceiling under concurrent load.
- [ ] Enforce the 10-minute ordinary target and 15-minute hard ceiling locally
  and in CI. Every long phase emits attributed progress, time, current/peak
  RSS, work counts, and cache decisions; budget exhaustion terminates that
  phase immediately.
  On December 15, [Compiler CI for `f4d28a706`](https://github.com/terlan-lang/terlan/actions/runs/49470803543)
  passed 34 jobs and skipped six. The final check finished 1,146 seconds
  after workflow creation, 246 seconds over budget. Workspace integration
  started at 668 seconds and took 462 seconds. Both the time before that
  job and its execution count toward the ceiling. [CodeQL](https://github.com/terlan-lang/terlan/actions/runs/49470803517)
  finished at 922 seconds. Job and step times are in workspace evidence
  `_validation/specialization-ownership-2026-12-15/pipeline`.
  The [next run on `c0d7af25b`](https://github.com/terlan-lang/terlan/actions/runs/49473859678)
  also passed 34 jobs and skipped six. Workspace integration began at
  753 seconds and took 489 seconds. The final check completed at 1,257
  seconds. [CodeQL](https://github.com/terlan-lang/terlan/actions/runs/49473859482)
  took 1,081 seconds from workflow creation to job completion.
  [Compiler CI on `1638bef06`](https://github.com/terlan-lang/terlan/actions/runs/49476840086)
  passed 34 jobs and skipped six in 1,124 seconds. Workspace integration
  started after 703 seconds and took 409 seconds, including 331 seconds
  of validation and 53 seconds of cache restoration. The workflow still
  exceeded the 900-second budget by 224 seconds.
  [CodeQL](https://github.com/terlan-lang/terlan/actions/runs/49476840039)
  finished after 961 seconds.
  The last three integration jobs all restored the exact prepared cache
  and reported that this scope did not require the library harness.
  They still logged 257, 257 and 259 compilation messages. On
  `1638bef06` the phase took 209.56 s to reach its first test, then
  103.31 s to complete all 44 tests. An offline nightly Cargo graph on
  that revision shows 558 shared units between library and integration
  plans. The integration plan adds the Terlan library, 30 binaries and
  one test executable. This graph is diagnostic only. Capture the hosted
  Cargo fingerprint reasons before attributing dependency rebuilds to
  any single cause. See `pipeline/units/audit.py` in the workspace
  evidence above.
  A Cargo 1.96.0 transfer probe reused both dependencies after
  extracting registry sources again and changing checkout timestamps.
  Removing one fingerprint in the temporary project triggered a rebuild
  and identified the missing file in Cargo's log. The proposed diagnostic
  enables that log only for Terlan integration. Six workflow tests
  passed. All 19 matrix rows forwarded the original Make invocation and
  returned its success and failure codes in 38 shell checks. See
  `pipeline/fingerprints`. The hosted rebuild cause is still open.
  [Compiler CI on `c05d79b2e`](https://github.com/terlan-lang/terlan/actions/runs/49487006395)
  passed 34 jobs and skipped six in 1,152 s, exceeding the ceiling by
  252 s. Terlan integration started after 730 s and took 406 s.
  [The job log](https://github.com/terlan-lang/terlan/actions/runs/49487006395/job/152348879619)
  shows 257 compilation messages and 44 passing tests. The fingerprint
  diagnostic was still queued when this revision ran.
  [CodeQL Rust](https://github.com/terlan-lang/terlan/actions/runs/49487006326)
  passed separately in 1,394 s, including 1,367 s for analysis. Both
  workflow timelines are recorded in `pipeline/timing.txt`.
  [Compiler CI on `0b617757c`](https://github.com/terlan-lang/terlan/actions/runs/49493647715)
  passed 34 jobs and skipped six in 1,090 s, still 190 s over budget.
  Both slow jobs started at 600 s. The [policy job](https://github.com/terlan-lang/terlan/actions/runs/49493647715/job/152371505613)
  took 483 s, including 275 s to build the library harness for test
  discovery. [Terlan integration](https://github.com/terlan-lang/terlan/actions/runs/49493647715/job/152371506112)
  took 462 s, including 257 s to build and 119 s to run 44 passing tests.
  Validate reuse of the prepared harness for owner discovery without
  skipping owner resolution or the separate PostgreSQL profile. Speeding
  up policy alone would leave integration over budget.
  [CodeQL Rust](https://github.com/terlan-lang/terlan/actions/runs/49493647717)
  passed separately in 1,418 s. See `pipeline/49493647715.builds.txt`
  and `pipeline/timing.txt`.
  Candidate `8bd3b0812093` publishes a list from the exact library
  harness during preparation. Policy checks the list against the job's
  digest and resolves changed owners. PostgreSQL keeps its separate
  profile. The orchestrator passed 19 unit tests, six workflow checks,
  Clippy and the hook suite. A Cargo fixture returned identical ordinary
  and ignored names through both paths. Policy rejected an unowned
  source without invoking Cargo. See `pipeline/inventory`. Measure both
  preparation and policy on hosted CI before claiming a time saving.
  [Compiler CI on `2691eeeb5`](https://github.com/terlan-lang/terlan/actions/runs/49498842860)
  passed 34 jobs and skipped six in 1,102 s, 202 s over budget.
  Integration started at 697 s and took 388 s, including 293 s of owner
  validation. The platform and policy jobs finished at 1,042 s and 988 s.
  [CodeQL Rust](https://github.com/terlan-lang/terlan/actions/runs/49498842579)
  passed in 1,089 s. This revision predates the inventory change.
  The [`11a6cc3aa` run](https://github.com/terlan-lang/terlan/actions/runs/49503850413)
  was cancelled after the documentation push.
  [Compiler CI on `4a2f429b4`](https://github.com/terlan-lang/terlan/actions/runs/49503971558)
  still ran the compiler owners and passed 34 jobs with six skipped in
  1,217 s. Integration ran from 720 s to 1,201 s. Policy finished at
  1,101 s. [Docs CI](https://github.com/terlan-lang/terlan/actions/runs/49503971493)
  passed in 873 s, including 716 s for Markdown hygiene.
  [Compiler CI on `6975008ad`](https://github.com/terlan-lang/terlan/actions/runs/49509540991)
  passed 34 jobs and skipped six in 997 s, 97 s over budget. Policy
  and workspace integration started at 572 s. Policy finished at 990 s
  and integration at 984 s. Both still exceed the limit independently.
  [CodeQL Rust](https://github.com/terlan-lang/terlan/actions/runs/49509540785)
  passed in 1,089 s. See `pipeline/timing.txt` for the complete inventory.
  [Compiler CI on `598c54847`](https://github.com/terlan-lang/terlan/actions/runs/49514797542)
  passed 34 jobs and skipped six. The final job ended at 1,105 s.
  Integration started at 728 s and finished at 1,092 s, including 54 s
  restoring the suite and 277 s validating the owner. Policy finished at
  991 s. Both paths exceed the 900-second limit.
  [CodeQL Rust](https://github.com/terlan-lang/terlan/actions/runs/49514797558)
  finished successfully at 1,152 s.
  [Compiler CI on `61b1b8b0e`](https://github.com/terlan-lang/terlan/actions/runs/49519812055)
  passed 34 jobs and skipped six. The final job ended at 1,207 s.
  Policy started at 671 s and finished at 1,196 s. Integration started
  at 809 s and finished at 1,194 s, including 61 s restoring the suite
  and 285 s running its tests. Both paths still exceed 900 s.
  [CodeQL Rust](https://github.com/terlan-lang/terlan/actions/runs/49519811949)
  passed at 1,228 s.
  [Compiler CI on `f9bb25fd2`](https://github.com/terlan-lang/terlan/actions/runs/49524695383)
  passed 34 jobs and skipped six. The final job ended at 1,016 s,
  116 s over budget. Policy ran from 575 s to 1,011 s. Integration
  ran from 576 s to 954 s, with 58 s spent restoring the suite and
  278 s running tests. [CodeQL Rust](https://github.com/terlan-lang/terlan/actions/runs/49524695359)
  passed at 1,070 s. Both workflows still exceed the release target.
  [Compiler CI on `ac244690a`](https://github.com/terlan-lang/terlan/actions/runs/49530247152)
  passed 34 jobs and skipped six. The final job ended at 1,028 s,
  128 s over budget. Policy ran from 527 s to 1,022 s, including 408 s
  of validation. The Rust suite finished at 955 s. [CodeQL Rust](https://github.com/terlan-lang/terlan/actions/runs/49530246926)
  passed at 875 s.
  [Compiler CI on `8769ca270`](https://github.com/terlan-lang/terlan/actions/runs/49534775596)
  passed 34 jobs and skipped six in 969 s, 69 s over budget. Policy
  and the Rust suite both finished at 962 s. Integration ended at 899 s.
  [CodeQL Rust](https://github.com/terlan-lang/terlan/actions/runs/49534775774)
  was cancelled at 1,085 s when the next push started a new run on
  `main`. Exclude it from successful completion timings.
  [Run 49537949198](https://github.com/terlan-lang/terlan/actions/runs/49537949198)
  and [run 49540084684](https://github.com/terlan-lang/terlan/actions/runs/49540084684)
  were cancelled with no failed jobs. [Run 49542316251](https://github.com/terlan-lang/terlan/actions/runs/49542316251)
  on `2f9c25922` had two failed jobs before cancellation. Shard 12 expected
  an obsolete REPL error for `missing_value` and compiled a dummy `native`
  body. Shard 7 used an undeclared `some` as an atom in the JavaScript
  emitter test. Verify all three fixtures with early name resolution
  enabled. A cancelled workflow can still contain real failures.
  Candidate `b319c9c` full local admission exceeded 15 minutes on 2026-12-12
  while still executing early focused Rust owners. Its correctness run remains
  useful evidence, but cannot certify this latency gate. Candidate `bbfd6893a`
  also exceeded the ceiling after the read-only interface fix. It ultimately
  failed after 1,786.62 seconds with exhausted disk space during integration
  compilation, after all 14 library shards passed (7,930 passed, 12 ignored)
  and workspace support tests passed. This is not a compiler correctness
  failure or successful full admission. Retained evidence:
  `target/compiler-push-2026-12-12/candidate-forty-two-failure-evidence.json`,
  `candidate-forty-two-library-results.json` and the archived reports. After
  reclaiming 5,088,392,704 bytes of inactive superseded tool binaries, an exact
  candidate retry reused all 14 library-shard receipts and passed all Rust
  checks, then failed the stale proof-owner gate described above. No full
  admission is claimed. The earlier sampled
  observation in `candidate-forty-two-budget-observation.json` is not a
  controlled-host certification. The timestamped
  observation and partial-run descendant resource samples are retained in
  `target/compiler-push-2026-12-12/candidate-forty-budget-observation.json`
  and `candidate-forty-resources.jsonl`; brief independent probes overlapped
  the run, so these are local diagnostic observations, not controlled-host
  release certification.
- [ ] Keep publication read-only until every candidate contract has passed.
  Tagging and release creation consume the already validated exact artifact;
  they do not rebuild or reinterpret the candidate.
- [ ] Make every remote failure reproducible through one printed local command
  using the same candidate plan and inputs. Platform-only failures remain in
  the final platform lane and cannot invalidate platform-independent results.
- [ ] Remove any gate whose result neither protects shipped behavior nor
  produces actionable release evidence. Generated counts, inventories, proof
  hashes, and manually synchronized reports cannot block publication.

## Database architecture direction

PostgreSQL is the sole database target for 0.0.11. SQL templates remain a standard Terlan feature. The compiler should type-check interpolated expressions and pass the SQL and typed parameter slots to the verifier supplied by the application's pinned `terlan-postgres` package. The verifier owns PostgreSQL grammar, placeholder rules, and schema-based checks. The runtime driver from the same package owns connections, transactions, and execution through libpq. Migration orchestration belongs in reusable tooling.

- [x] Run the standalone `terlan-postgres` verifier against a parameterized query exported by `terlc emit-core`. The verifier checks PostgreSQL statement syntax and placeholder positions offline without linking libpq.
- [x] Load the selected Git package's `sql-verifier-v1.wasm` during type checking and locate diagnostics at the SQL template. Verified a generated application offline with a compiler built without libpq, a revision change with a warm cache, and a driver-free executable with no PostgreSQL adapter or libpq linkage.
- [x] Extend the package verifier to receive typed parameter slots and return query classification, result shape, and schema diagnostics. Verified package-derived wildcard columns and transaction requirements in emitted Core IR, and schema-only changes invalidating a warm application check.
- [x] Remove the built-in PostgreSQL parser from the compiler. Production analysis requires a pinned package exporting `sql_analyze`. Compiler manifests, lockfile, normal dependencies, and development dependencies exclude `sqlparser`. Compiler tests use the pinned package Wasm fixture through the production host. Verified 140 SQL library tests, 16 package tests, the live PostgreSQL migration and snapshot test, the migrated SQL quality command, and a generated consuming application with the final compiler build.
- [x] Build the tasks application selecting the pinned PostgreSQL adapter. Verified transaction commit and rollback through the existing actor-owned connection and worker, migration replay, worker retries, and idempotency.
- [x] Verify bound reads of committed and rolled-back task titles through the pinned PostgreSQL driver. `make test-db` passes migration, HTTP transaction, worker, and bound-read checks against a disposable PostgreSQL database.
- [x] Fix the typed SQL projection layout in native images. A script projecting three columns into a named row failed at runtime with `managed_execution.allocate` when the application declared no `List[String]`. The SQL transition synthesizes this list after collection discovery. The compiler now inventories both the column names and the query result type. All eight collection tests passed, including `inventories_sql_projection_and_result_layouts`. The rebuilt compiler ran optional and ordered multi-row queries against PostgreSQL 18 with text and integer bindings.
- [x] Check snapshot discovery in a generated consumer with a warm cache. Turlo's `make test-postgres-verifier` adds the package catalog after a successful check of the unchanged source. The next check locates the missing `snapshot_names.id` at the SQL template. Selecting `snapshot_probe.id` then succeeds.
- [x] Check the diagnostic when the application selects a driver it has not registered. Generated applications expose `connect_driver`, and the fixture regression verifies default-provider delegation and rejection of an unknown driver before connection.
- [x] Extract migration execution and snapshot capture from `terlc db`.
  The independent `terlan-migrations` tool owns creation, validation, history
  comparison, plans, snapshot persistence, and adapter initialization. The pinned
  PostgreSQL package owns command dispatch, locking, atomic batches, history
  reads/writes, guarded development rebuilds, and catalog capture. The compiler's
  built-in executor, history SQL, and catalog implementation have been removed.

Live compiler commands require `scripts/Migrate.terls` in the nearest project.
Missing adapters report `db.migration.adapter_missing` before dependency
startup or database connections. Existing projects pin and fetch the provider,
then run `terlan-migrations init --adapter postgres.Commands`. Initialization
preserves application-owned scripts. Offline migration commands remain
available without a provider. The compiler retains argument parsing, URL and
development safeguards, and scoped project dependency startup.

Generated and non-web applications share `postgres.Commands.run`. The tasks
app pins local unpublished revision `4204dff8bc255513899faddaddd7edc2bda0adbb`.
The initialized non-web library regression verifies package fetch, script
checking, apply, replay, status, snapshots, and confirmed rebuilds. Explicit
development/confirmation flags, loopback targets, protected transport, and
connection overrides remain enforced. Failed rebuilds restore the old schema
and data.

The shared snapshot contract remains `terlan.db-schema-snapshot.v1`.
Package capture reproduces the complete saved legacy snapshot fixture, including
enum order, generated/identity columns, constraints, indexes, and views.
Snapshots require applied, matching migrations and reject corruption or drift.
Compiler delegation preserves caller-relative output paths by passing absolute
paths to the application script.

Verified after removal: 91 database-command tests, 29 PostgreSQL runtime tests,
18 migration quality tests, six SQL quality tests, non-web missing-adapter and
forwarding checks, package snapshot compatibility, and the strengthened package
migration regression. The full live compiler lifecycle now invokes a pinned
package project and verifies locking, rollback with the original SQL error,
schema drift, replay fingerprints, and typed SQL. Both rebuilt quality commands
pass. Version-two live evidence identifies the required package revision; the
migration quality check rejects reintroduced built-in command execution.
The gate builds the compiler and standalone tool before running that lifecycle.

MySQL driver development, dialect verification, and live integration remain
deferred beyond 0.0.11.

- [x] Fix the native lowering failure discovered by the non-web delegation
  fixture. Contextual Boolean casts could hide short-circuit control flow in
  an inline `case` assertion containing runtime argument lookups. Normalization
  now preserves that control boundary. All 23 case-lowering tests and the
  unchanged inline assertion pass with the rebuilt compiler.

- [x] Error finding from the package-backed migration lifecycle: a failed
  libpq batch returned its connection before draining the result stream.
  Rollback could then mask the SQL error with “another command is already in
  progress.” The worker now retains the first error while draining to completion,
  and accepts/discards successful query result sets in batches. The strengthened
  Terlan migration regression verifies the original missing-table error,
  rollback/recovery, and query statements at the beginning and end of a batch;
  29 PostgreSQL runtime tests pass.

- [x] Preserve projected values across recursive calls in imported
  constructors. In Mario on 2026-12-14 local debug `8571910f` accepted
  `trading.journal.JournalEntry` and `TrialBalance` under `check`. The
  Chapter 2 test build failed with `native_ir.call_profile_missing` rooted
  in `native_ir.call_capture` for unavailable scalar `unit` in both
  constructors. Bind `[{_account, unit} | _rest] <- debits` in a `when`
  with `debits: List[{AccountNumber, StatementAmount}]`, then evaluate
  `{sum_column(debits, unit, 0), sum_column(credits, unit, 0)}` where
  `sum_column` recursively checks the amounts. The second constructor
  passes the same projection to recursive journal replay and uses it
  again to construct the control total. Splitting the list and tuple
  patterns into two bindings still failed. Original sources and test log
  are in Mario's `target/roadmap-0.0.11-mario/warren-chapter02/`.
  The control version passes the projected value as a parameter to
  `admit` and `summarize` using a tail call from a `case`. On the same
  local build all seven Chapter 2 tests passed with 20/20 declarations
  covered. Keep the original bindings as the regression case.
  **December 14 isolation.** Linux compiler SHA-256 prefix `8ed07b51`
  accepted both original constructors under `check`, then failed native
  lowering at the unavailable `unit` capture. Renaming only the identifier
  `unit` to `measure` in those two files let the same seven tests pass with
  18/18 declarations covered. The tail-call control passed 7 tests and
  20/20 declarations. Even `case value { unit -> unit }` with an `Int`
  input attempted to compare the input to `Unit`. In a tuple inside a
  list, the same literal classification omitted the binding from the
  continuation. Preserve `Unit` and the explicit atom representation
  independently of lowercase variable names.
  **December 14 fix.** Linux debug compiler SHA-256
  `9dccad754a312380ef3cb70c0a6ce7ecb5daaa82b987c9a792ec8993f91e8b06`
  treats a lowercase variable named `unit` as a binding in scalar,
  structured and specialized patterns. The two executable reductions
  returned 42. All 111 focused native lowering tests passed, including
  both new cases. In separate Mario copies, `make core-warren-chapter-02-test`
  with this compiler passed all seven tests on the unchanged original
  constructors (18/18 declarations) and the control (20/20). The compiler
  needed no change to continuation capture or recursive calling conventions.

- [ ] Converge native continuation profiles for valid mutually recursive
  receiver helpers. Mario's contract-aware basket planner passes source
  checking, but native planning classifies the ordinary recursive cycle
  `build_intents/8 -> build_marked_intents/10 -> build_delta_intents/10 ->
  build_intents/8` as suspending and then cannot assign any member a continuation
  profile. The terminal diagnostic is `error[native_ir.call_profile_missing]`;
  each member reports `native_ir.call_then` with a missing or non-composable
  continuation target, and all callers consequently fail lowering. These
  functions contain deterministic list recursion and typed `Result` control;
  they do not perform process suspension, I/O, or native effects. Do not require
  an application rewrite that duplicates the planner or changes its recursive
  decomposition merely to influence native profile inference.

  Additional SPY regression (2026-12-13, debug snapshot `fd2dbb9e`):
  from Mario's `packages/trading-data`, `terlc check tests/trading/data/session/SessionReplayBatchCursorTest.terl`
  exits 0. From Mario's root, `USE_EXISTING_TOOLCHAIN=1 make data-session-batch-cursor-test`
  fails before running any of five tests. The mutually recursive receivers
  `SessionReplayBatchCursor.run_admitted/1 -> continue_after/3 -> run_admitted/1`
  produce `native_ir.call_profile_missing`: the first depends on a non-composable
  target and the second reports `native_ir.call_then` with no continuation
  profile. Each transition advances the source offset or returns an error.
  The independent collector suite passes 4 tests (34/34 declarations). Require
  native execution of the cursor suite, including mid-session restore and the
  unconsumed suffix across sessions. Frozen toolchain and logs:
  `mario/target/goal-continuation-2026-12-13/latest-compiler-fd2dbb9e/`
  (`incremental-cursor.log`, `incremental-collector.log`, `toolchain/snapshot.sha256`).
  The 09:40 development build `839fdd0b` also fails before cursor test
  execution with the same two-method cycle. See
  `mario/target/goal-continuation-2026-12-13/latest-compiler-839fdd0b/cursor.log`.
  The 10:53 debug trio (`ad56e22d`, `43ea4cc5`, `838dc683`) still fails
  the production cursor with `native_ir.call_profile_missing` in 29.40 s
  and the isolated cycle with `native_ir.unsupported_application_function`
  in 9.96 s. See `data-session-batch-cursor-test.log` and
  `validate-recursive-receivers.log` in
  `mario/target/goal-continuation-2026-12-13/latest-compiler-ad56e22d/`.

  **Direct self-recursion is also affected (2026-12-13, ad56e22d).**
  From Mario run `make validate-recursive-window TERLC=../terlan/terlan/target/debug/terlc`.
  The new `ReadWindowTest.terl` source checks, then fails native image
  admission with `native_ir.unsupported_application_function`. The only
  recursive edge is `ReadWindow.consume_until/4` calling itself on the tail
  of a finite List[Int]. Return type: `Result[{Int, ReadWindow}, Int]`.
  A standalone copy with no ChunkCursor also fails. Changing ONLY the
  recursive receiver and its call sites to an ordinary function with the
  same explicit first argument makes both tests pass, keeping the public
  receiver, result layout and recursion unchanged. This control is not a
  production workaround. The real `make data-session-batch-advance-test`
  reports `native_ir.call_profile_missing` because
  `MinuteBarWindow.consume_until_close/4` depends on itself as a
  non-composable suspension target. Require both the small receiver case
  and real batch suite in addition to the mutual recursion case.
  Evidence under `mario/target/goal-continuation-2026-12-13/latest-compiler-ad56e22d/`:
  `window-native.log`, `validate-recursive-window-window.log`,
  `window-control/{receiver,function}.log` and the isolated function source.
  The same receiver-to-explicit-argument diagnostic on a disposable copy
  of the full trading-data package passed all ten batch tests with 31/31
  declarations covered in 97.40 s. See `window-data-control.patch` and
  `window-data-control.log` beside those files. Both minimal receiver
  regressions still fail on the 11:15 development compiler `660bb5c6`.
  Candidate `88a6011f` passed both native reductions in a fresh package
  (two direct and four mutual recursion tests). Evidence:
  `mario/target/goal-continuation-2026-12-13/candidate-window-88a6011f/{ReadWindowTest,ChunkCursorTest}.log`.
  The same pinned candidate passed the unmodified Mario native suites
  `make data-session-batch-advance-test` (10 tests, 31/31 declarations,
  117.80 s) and `make data-session-batch-cursor-test` (6 tests, 17/17,
  109.63 s). See the corresponding make-target logs in that directory.
  These tests exercise the production receivers on synthetic input, not
  the full historical dataset.
  Candidate evidence does not establish that the main development build
  contains this fix or that the full SPY reader executes.

  **Domain-neutral receiver regression (2026-12-13):** from Mario run
  `make validate-recursive-receivers TERLC=../terlan/terlan/target/debug/terlc`.
  The isolated package at `validation/native-recursive-receivers` imports
  only std List and Result. Its cursor consumes a strictly shrinking list via
  `run_admitted/1 -> continue_after/3 -> run_admitted/1`. No actor, market
  data, native plugin or user-defined error union is needed. On `839fdd0b`
  source checking succeeds, but native admission reports
  `native_ir.unsupported_application_function` (suspension target outside the
  closed composable set, `composable={}`). This is earlier than the full
  SPY profile diagnostic; verify both rather than assuming an identical cause.

  With the same test file, both `--name consumes_one_boundary` and
  `--name rejects_first_boundary` fail before execution, including the path
  that would return Err without traversing the recursive edge. Changing
  **only** `next.run_admitted()` to `Ok(next)` in a disposable control makes
  both selected tests execute and pass. That control cannot handle multiple
  boundaries and is not a fix. Require all four original tests and the SPY
  cursor suite to pass. Evidence beside `cursor.log`: `recursive-receivers.log`,
  `recursive-consumes_one_boundary.log`, `recursive-rejects_first_boundary.log`,
  `one-control.log`, `reject-control.log`, and the `acyclic/` comparison tree.

  Reproduction from Mario on 2026-12-12:

  ```text
  target/contract-grid-toolchain-afe710f2/terlc test \
    packages/trading-core/tests/trading/domain/instrument/InstrumentDefinitionFixture.terl \
    packages/trading-core/tests/trading/portfolio/planning/InstrumentPlanningMarkTest.terl \
    packages/trading-core/tests/trading/strategy/sizing/ControlBasketOrderPlannerTest.terl \
    packages/trading-core/tests/trading/strategy/sizing/MultiplierAwareBasketSizingTest.terl
  ```

  The same roots source-check successfully in 25.29 seconds at 463,208 KiB
  peak RSS. Native planning fails before executing tests after 1 minute 44.64
  seconds at 603,644 KiB peak RSS. The immutable compiler SHA-256 is
  `afe710f23f6e0d8d8fa5e77a5e8d9ac933f30e4ed7fa2783e780dce46475a9d4`;
  its sibling VM SHA-256 is
  `92c7499940fa98b0f6bd05dfc6896743b1c8830ae55eb23394d4c43d3085b5a9`.
  Complete evidence is retained in Mario at
  `target/contract-aware-basket/focused-check-4.log`,
  `target/contract-aware-basket/focused-check-4.time`,
  `target/contract-aware-basket/native.log`, and
  `target/contract-aware-basket/native.time`. Add a domain-neutral native
  regression with a three-function receiver cycle returning a closed
  `Result[List[T], E]`; verify imported/generic specialization and distinguish
  genuinely suspending recursion from ordinary recursion before closing this
  finding.

  A smaller independent Mario ledger now proves that mutual recursion and
  generic list payloads are not required. `OrderProjection.replay/2` is a
  deterministic self-recursive receiver over `List[OrderEvent]` returning
  `Result[OrderProjection, OrderReplayFailure]`; its only recursive call is the
  successful fold step. All six selected ledger sources and their test module
  pass source checking in **2.56 seconds** at **220,136 KiB peak RSS**, but
  native planning rejects `replay/2` as depending on its own non-composable
  suspension target. Five callers then fail with
  `native_ir.call_profile_missing` and `native_ir.call_then` before any of the
  ten tests execute. The failed native command took **3.77 seconds** at
  **180,016 KiB peak RSS** on immutable compiler
  `99395be7cdc608ff7179d2a45ecff8d9679e24a6a81ec31f064de6f3dabd3879`
  from source revision `245944b1285c776230efac39b56554247f03a8e4`.
  Preserve both regressions: one direct self-recursive receiver and one mutual
  receiver cycle, so a fix cannot special-case either call-graph shape.
  Exact logs, statuses, and timing are retained under
  `target/roadmap-0.0.11-mario/core-ledger/`.
  Revalidation against the newest stable debug artifact observed from the live
  development checkout, compiler
  `7d4f043e01e67d71ca086f564cac597c231a2e7b48926134a766ecdea21719c1`,
  produces the identical diagnostic in **5.38 seconds** at **180,180 KiB peak
  RSS**. The executable is frozen with its sibling VM and worker; because the
  source checkout at HEAD `a2f61a66bc7a3eece4a5757d056cbc16b5ac938e` contained
  uncommitted parallel compiler work, this is diagnostic revalidation rather
  than release admission. Exact artifact hashes and source status are retained
  under `target/roadmap-0.0.11-mario/core-ledger/latest-7d4f043e/`.

## Mario external finding reconciliation

- [ ] **Serial script image reuse across paths, 2026-12-15, local 0.0.11 `e57bd305c768`.**
  In an empty working directory create `copy/Origin.terls` and
  `scripts/Origin.terls` with identical contents. Run the following
  commands sequentially in the same directory with the matching local
  VM, worker and standard library.

  ```terlan
  import std.io.Console.{println}.
  println("origin");
  Unit.
  ```

  ```sh
  terlc run copy/Origin.terls
  terlc run scripts/Origin.terls
  ```

  The first prints `origin` and writes `_build/vm/script_Origin.tvm`.
  The second reports missing `_build/vm/scripts_Origin.tvm`. Only the
  singular filename is present. No concurrent build is needed.
  Check whether script path, derived module name and output path
  agree across cache hits. Require both runs to print `origin` in
  either order. Mario encountered this on `HullRollingCaps.terls`
  and runs the full replay in a separate working directory.

- [ ] **Local struct named Term gives misleading field errors, 2026-12-15.**
  With local 0.0.11 `e57bd305c768`, rename the private struct
  `Redemption` and its uses to `Term` in a copy of Mario's
  `packages/trading-statistics/src/trading/statistics/term_structure/Jamshidian.terl`.
  From trading-statistics run `terlc check src/trading/statistics/term_structure/Jamshidian.terl`.
  The declaration is accepted but field reads report
  `field access requires struct receiver, found Term`. The type parser
  resolves the built-in Term. Diagnose the conflict at declaration or
  resolve the local type consistently. The name Redemption works.

- [ ] **Opaque optional rate fails local representation access, 2026-12-15.**
  In Mario's `validation/derivatives` run local 0.0.11
  `e57bd305c768` with `terlc check src/validation_derivatives/OpaqueOptionalRate.terl`.
  The module can construct `pub opaque type Mapping = Option[ContinuousRate]`
  but `pub offset(f: Mapping): Option[ContinuousRate] -> f` reports
  `type_mismatch`, expecting the expanded some/none union. The same
  defining-module access works for tuple representations in
  `trading.pricing.term_structure.Gaussian`. Check union normalization
  when resolving an opaque representation inside its defining module.
  Keep the nominal boundary for external callers. Mario's
  `Transformed.Mapping` uses a named optional field as a workaround.
  Hull §34.5 also reproduces this with a tuple containing an optional
  element. In a module importing `std.core.Option.{Option}` declare
  `pub opaque type Band = {Option[Float],Float}.` and
  `bounds(b: Band): {Option[Float],Float} -> b.` The same local
  checker expects `((some, Float) | none, Float)` and finds `Band`.
  Cover nested unions as well. Mario's `Accrual.Band` uses a named
  struct with a validating constructor.

- [ ] **Opaque representation resolves to an unrelated public type, 2026-12-15.**
  On local 0.0.11 `e57bd305c768`, in a copy of Mario replace the
  private struct name `JointGrid` with `Model` throughout
  `packages/trading-core/src/trading/pricing/option/joint/JointTree.terl`.
  From trading-core run `terlc test tests/trading/literature/hull/chapter27/JointTreeTest.terl`.
  The five tests pass. From trading-statistics run
  `terlc test tests/trading/literature/hull/chapter27/JointPricingTest.terl`.
  The local representation accessor `model(t: JointTree): Model -> t`
  fails with `type_mismatch`, expecting the unrelated
  `trading.statistics.portfolio_credit.Portfolio.Model`. Preserve the
  defining module identity of the opaque representation when loading
  dependencies. The private name `JointGrid` works in both packages.
  Preserve rejection of unrelated nominal types and missing implied
  fields in Mario's `validate-joint-tree-types` control.
  The same failure occurs in the defining package on e57bd305c768.
  In a copy of `packages/trading-core/src/trading/pricing/measure/Numeraire.terl`
  rename the private `ReferenceWeights` to `Weights` in its four uses.
  From trading-core run `terlc check src/trading/pricing/measure/Numeraire.terl`.
  Both checks of the short name required the unrelated
  `trading.pricing.option.numerical.Stencil.Weights` in the accessor
  `weights(m: Measure): Weights -> m`. The original name passes.
  See Mario's `target/hull-28-weights.log`.

- [ ] **Branch mismatch surfaces during native lowering, 2026-12-15.**
  On Mario's local 0.0.11 toolchain `e57bd305c768`, in a copy of
  `scripts/HullPathChecks.terls`, change the first expression of
  `check/2` from `assert(if { g.n <= 12 -> condition; _ -> true })`
  to `if { g.n <= 12 -> assert(condition); _ -> Unit }`, retaining
  the existing path comparison for `condition`. Running the script
  reports `native_ir.call_profile_missing` with a nested
  `native_ir.shared_completion_type` (Bool versus Unit), followed by
  missing profiles for the callers. Diagnose incompatible branch results
  at the expression during source checking or consistently discard both
  values in statement position, according to the language rule. The
  enclosing assertion in the checked-in version runs successfully.

- [ ] **Optional tuple after a list case, Hull §27.4, 2026-12-15.**
  From Mario root with the local 0.0.11 tools (compiler SHA-256 prefix
  `e57bd305c768`), run
  `target/hull-local-26/bin/terlc run validation/terlan/OptionalPair.terls`.
  The RHS of `Some({value, tail}) <- case xs { ... }` returns a pair of
  a Float and a list for both the empty and two-element inputs. The
  singleton selects None. Expect 100, 5 and −1 in order, with exit 0.
  Two runs printed −1 twice and failed with `tvm.managed.aggregate_field`
  in entry 12406960724226430953. In the original tree the empty-list
  branch ran and the successful pattern fell through to None, losing
  every terminal layer. Extracting the case into a function with explicit
  result `Option[{Float, List[Node]}]` restored the results. Compare
  `successors` and `values` in Mario's
  `packages/trading-core/src/trading/pricing/convertible/Tree.terl`.
  Cover both valid payloads and the missing case across the script and
  test runners. Keep the explicit helper as a control.

- [ ] **Concurrent script outputs, 2026-12-15, local 0.0.11 compiler `e57bd305c768`.**
  In Mario with the matching VM, worker and standard library, running
  `terlc run scripts/FormulaTests.terls` and
  `terlc run scripts/CheckVocabulary.terls` concurrently in the same
  working directory during the cumulative Hull check intermittently
  failed with “expected native image `_build/vm/scripts_CheckVocabulary.tvm`”.
  A second build was active in the workspace. The named image was absent
  afterwards. The serial rerun of the same sources passed. No assertion
  failure was reported. Check for shared output cleanup between image
  emission and startup. Exercise two different entry scripts repeatedly
  and require both runners to load their own images. Mario serializes
  repository-root script invocations with `flock scripts` in the meantime.

- [ ] **Hull §26.3, 2026-12-15, local 0.0.11 compiler `e57bd305c768`.**
  From Mario's `packages/trading-core`, run
  `terlc test tests/trading/literature/hull/chapter26/ExerciseTest.terl`
  with the matching local VM, worker and standard library. In
  `domain/instrument/option/OptionExerciseSchedule.terl` under `src/trading`,
  replace the nonempty check in the Bermudan validator with
  `exercise_times != [] and bermudan_violation(exercise_times, -1) == None`.
  Checking accepts this comparison. Native lowering reports
  `native_ir.operator` on a managed list of timestamps versus
  `Cast(List() as List(Never))`, then `native_ir.call_profile_missing`
  for the caller. The explicit empty-list pattern passes. Verify both
  equality and inequality on empty and populated lists of records.
  A separate inference case occurs in `pricing/option/tree/Lattice.terl`.
  Substitute `let locked = uniform(grid.first, None, []);` then
  `let strikes = uniform(grid.steps - grid.first, Some(strike), locked);`
  for the call to `fixed_strikes` inside `scheduled`. The consumer
  expects `List[Option[Float]]`. Checking diagnoses expected
  `(some, Float)`, found `none`. The explicit helper parameter
  `xs: List[Option[Float]]` preserves both variants. Check contextual
  union inference across these generic calls or document the required
  widening. Recheck Mario's Chapter 13, 21 and 26 trees after a fix.

- [ ] **SPY recheck, 2026-12-15, optimized `6975008ad`, Polars `166cde6`.**
  The Option bound-output change does not clear the following gates.
  From Mario: `bash build/spy-latest.sh make -k spy-receiver-projection-test validate-managed-case-scrutinee session-swarm-runner-test`.
  The minimal projection still loses `projection_provider.selection.Path.accounts/2`;
  the managed fixture still fails on the optional lookup case. The swarm
  fixture fails before execution after 8:24.44 (3,686,736 KiB peak RSS).
  Four nested `native_ir.collection_value` diagnostics: two references to
  `SessionBallot` lowering `Some(decision)` as `AtomLiteral(none)` and
  two unresolved `Named(StrategyFailure)` payloads in `resume_46/6`
  and `resume_39/6`. The 28 downstream `call_then` errors are not 28
  independent regressions. See Mario
  `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/cohort-latest-6975008ad-U6TK.log`.
  Recheck the full SPY application and independent timing runs after these
  reduced cases pass. No verified historical replay on this build.

  **Isolated candidate comparison.** On Mario snapshot `9a3b0033f19f`,
  optimized tree `336cd9e6c434` passed the unchanged swarm target in
  711.17 s at 3,368,804 KiB peak RSS with a separately pinned VM and
  worker. Four tests covered 35/35 declarations, including resumed
  accounts and grid ordering. That snapshot failed on `4a2f429b4`.
  Mario snapshot `1d7c1d030392` used for the `6975008ad` report adds
  nine files and changes the Makefile. All 3,023 other original
  inputs still match. On the newer snapshot, test-profile candidate
  `31d5eec0ed3e` built and executed the original projection application
  and passed all three managed-case tests. See `integrated/cohort/swarm-reuse`
  for the separate inventories and owner migration. These checks leave
  the full release replay and timing gates open.
  All four swarm tests passed on the newer snapshot in 1,386.42 s,
  but the target failed at 35/40 declarations. Its directory coverage
  includes five new declarations in `MovingAverageControl` and
  `MovingAverageControlState`. The target runs only the swarm test file.
  Running the existing control test alongside the four swarm tests
  passed all five cases with 40/40 declarations in 2,399.78 s and
  3,875,008 KiB peak RSS. The change adds one test file to Mario's
  `session-swarm-runner-test` target and preserves the entire directory
  and the 100% threshold. Both test files matched the working checkout
  and its dry run matched the tested command. This closes the coverage
  gap on the migrated snapshot. Repeat on the final release tools.
  See `integrated/cohort/swarm-reuse/recheck/combined.log`.

- [ ] **2026-12-15: contextualize a let-bound Err in result equality
  or reject it at source level.** On optimized `4a2f429b4`, in Mario
  `packages/trading-session-replay/tests/trading/data/session/SessionReplayPlanTest.terl`,
  `active_chain_checks_every_link_before_closing_facts`, replace
  `let failure = SessionReplayPlanViolation.INVALID_ACTIVE_BAR;` with
  `let rejected = Err(SessionReplayPlanViolation.INVALID_ACTIVE_BAR);`
  and each `== Err(failure)` with `== rejected`. The left side is a
  concrete `Result[SessionReplayPlan, SessionReplayPlanViolation]`.
  `bash build/spy-latest.sh make data-session-replay-plan-test` reaches
  native lowering and reports `native_ir.operator` for incompatible
  ManagedRef identities (`$native_call_result` versus `rejected`) under
  `native_ir.call_profile_missing`. The standalone Err has no explicit
  success type. Check consistent instantiation or give a type diagnostic.
  Contextual inline Err passes all four tests. Logs in Mario
  `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/`:
  `plan-before-4a2f429b4-AKAY.log` (snapshot `d7c055e4ea98`) and
  `plan-baseline-4a2f429b4-ogIS.log` respectively.
  The unchanged failing snapshot passed all four tests and covered 18/18
  declarations in 8.31 s on optimized candidate tree `336cd9e6c434`
  with a separately pinned VM and worker. Test-profile tree `0b62464ed40d`
  passed five controls covering local and inline `Err`, reversed operands,
  a local `Ok` and a nested `when`. An incompatible string error failed
  source checking with `type_mismatch`. Repeat on the release toolchain
  before closing. See `replay-plan` in the December 15 validation archive.

  On optimized tree `d38fd91aa4d9`, all five positive checks and
  tests passed. The incompatible error produced `type_mismatch` on
  the binding. The original Mario snapshot required the receiver
  migration first. With the stored `Err` unchanged, all four cases
  passed. Explicit source coverage found three untested declarations
  (18/21). Checking each emission policy and the zero and one omitted
  intervals raised coverage to 21/21 on both the stored and inline
  `Err` variants. Only these test additions were applied to Mario.
  See `integrated/unified/checks`. Repeat on the final release tree.

- [ ] **2026-12-15: retain a provider-private recursive helper through
  nested imported generic receiver specialization (SPY release blocker).**
  From Mario: `bash build/spy-latest.sh make spy-selection-build`.
  Optimized Terlan `2691eeeb5`, Polars `166cde6`, Mario `be33982f4159`:
  source check passes; native application closure fails after 7:24.44
  (3,990,504 KiB peak RSS), before replay:
  `error[native_ir.unresolved_call]: trading_session_selection_runner.SpyControlReplay.trading.backtest.application.selection.IdentifiedSelectionPath.accounts/2 has no function in the native application closure`.
  Inspect the apparent caller prefix on an already provider-qualified
  symbol. `SpyControlReplay.terl:134` calls `study.report()`,
  `RollingControlStudy.terl:206` binds `Some(accounts) <- active.standalone_accounts()`,
  and `IdentifiedSelectionPath.terl:160` tail-calls its own private
  non-generic `accounts/2` (defined at 143, recursive at 150).
  Regress with three modules, two generic receivers, a private recursive
  projection returning an optional list of products, and a caller-local
  binding named like the helper. Check empty, successful and failed
  projections in the native application without exporting the helper.
  Log: `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/latest-2691eeeb5-T14M.log`.
  This earlier failure does not clear the two independent control and
  trade-fitness failures on the same revision.
  **Reduced reproducer:** from Mario run
  `bash build/spy-latest.sh make spy-receiver-projection-test` (no data,
  no market dependencies). See `validation/receiver-projection/provider/src/projection_provider/selection/Study.terl`.
  In otherwise identical two-package applications on `2691eeeb5`:
  `Some(accounts) <- study.active.standalone_accounts()` passes native
  execution, but `let active = study.active;` followed by
  `Some(accounts) <- active.standalone_accounts()` passes source checking
  and fails release lowering with missing
  `projection_consumer.Replay.projection_provider.selection.Path.accounts/2`.
  Preserve this local binding in the regression. Also reproduced with a
  locally constructed path (1.38 s native build to failure), even with
  an explicit receiver import, a renamed result binding or a flattened
  module namespace. Same log directory: `embedded-2691eeeb5-DMcz.log`,
  `projection-hidden-2691eeeb5-URZM.log`, `variants-2691eeeb5-Claf.log`.
  Two independent CLI builds (`7a3155baf9df` and `87db39ac6ca0`) reproduced
  the failure with the six original files. Both direct-access controls
  built and exited successfully. The diagnostic prints the caller module
  followed by the requested symbol. The combined text alone does not
  establish that the compiler looked up a double-prefixed name.
  With CLI `ccf172652265` the same test fails in ordinary mode and runs
  with explicit coverage, which preserves calls through the record
  forwarder and projection passes. Check that inlining a specialized
  receiver cannot move its private calls into another source module.
  Require ordinary native execution and keep the negative visibility
  tests. See `private-projection`.
  Confirmed the local binding still fails on optimized `4a2f429b4`
  (Polars `166cde6`), log `diagnostics-4a2f429b4-btTV.log`.
  On candidate tree `d38fd91aa4d9`, projection inlining preserves the
  original receiver when moving it would transfer a provider call into
  a different source module. All 68 focused tests passed, including
  private visibility checks. Test-profile CLI `31d5eec0ed3e` built and ran
  the six unchanged Mario files and the direct-access control without
  coverage. Both checked empty input, ordered rows and a missing second
  value. The helper remains private. See `private-projection/fixed`.
  For the full selection runner, a copy of Mario snapshot `9a3b0033f19f`
  passed source checking on tree `0b62464ed40d` in 230.40 s after removing
  1,012 repeated owner arguments in 832 files. The original and transformed
  inventories and patch are in `private-projection/selection`. Require
  the full application build on the release toolchain before closing.

- [ ] **2026-12-15: reconcile explicit source coverage with generic
  receivers.** On optimized `0b617757c`, Polars `166cde6`, Mario
  snapshot `5fe2c2f52a43`, `bash build/spy-latest.sh make spy-member-cost-test`
  passes three tests but reports only 2/2 declarations for the explicit
  `MemberCostSample.terl` source (one generic constructor plus three
  generic receivers: `record`, `complete`, `milestone`). Run the negative
  control from Mario:
  `bash build/spy-latest.sh bash -ec 'cd validation/spy-session-cost && "$TERLC" test tests/spy_session_cost/MemberCostSampleTest.terl --name invalid_clock_cannot_enter_a_sample --coverage-source src/spy_session_cost/MemberCostSample.terl --coverage-threshold 100'`.
  This runs only one test, never invokes `milestone`, yet still succeeds
  with 2/2 (100%). Inspect source spans for imported generic receivers,
  inlining, native-image reachability and specialization deduplication;
  cause not established. Require a regression distinguishing full coverage
  from a missing receiver. If only emitted callables count, label that
  metric and provide a strict explicit-source gate for source coverage.
  Logs under Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/`:
  `sample-clock-0b617757c-pEh1.log`, `sample-filter-0b617757c-QOpU.log`.

  In an isolated copy of these two files, CLI `7a3155baf9df` reported
  2/2 for the complete suite, the invalid-clock test and the gap test.
  The checked test module calls both receivers. All three native images
  contain only two distinct production declaration spans, the constructor
  and `record`. Neither `complete` nor `milestone` appears in the debug
  records. Check projection replacement and collect an independent
  denominator for explicitly selected sources. A separate two-receiver
  fixture with CLI `87db39ac6ca0` reported 0/0 and passed both with and
  without a test filter. Require 2/2 on the full fixture and a failure at
  1/2 with only `checks_ready` selected at a 100% threshold. Check both
  file and directory selection. See `receiver-coverage/minimal`.
  Candidate `0b62464ed40d` passed 18 compiler tests. Both source modes
  now report 2/2 for the full fixture and fail at 1/2 for the filter.
  On the original two Mario files the full suite and gap test report
  4/4. The invalid-clock test reports 3/4 and names `milestone/1`,
  including when repeated after the full suite. The syntax-migrated
  Mario control copy also passed 17 tests with 19/19 and 86/86 using
  this inventory in 107.34 s. These are focused test-profile results.
  Repeat the application target on the optimized release candidate.
  See `receiver-coverage/candidate`.

  Optimized tree `d38fd91aa4d9` reproduced 2/2 and the expected 1/2
  threshold failure for both file and directory selection. The original
  Mario tests produced 4/4 for the full suite and the gap case. Selecting
  the invalid clock case before and after the full suite reported 3/4
  with `milestone/1` missing. Both evaluation control suites passed
  (17 tests, 19/19 and 86/86) in 22.34 s. See
  `integrated/unified/checks/verify.sh` and `control.log`.

- [ ] Clarify numeric separators in floating literals and locate a bad
  literal in formatter and test diagnostics. Optimized `b981bd37b` also
  rejects `1_000_000.0` in `ReturnOverlap.pearson_ppm` during `terlc check`
  with the correct source span but `invalid literal or identifier`.
  Log `overlap-src-b981bd37b-H7Uz.log` under Mario's SPY joint logs.
  On 2026-12-15 debug terlc
  `a7825e18d8aa` accepted `1_000_000` but replacing `1000000.0` by
  `1_000_000.0` in `premium` in the adjacent Mario statistics test
  `tests/trading/literature/hull/chapter12/NoteTest.terl` gave
  `parse_error: invalid literal or identifier` from fmt and
  `cannot parse test module layout: invalid literal or identifier` from
  test, without the token location. Run both from
  `packages/trading-statistics`. Verify the accepted forms against the
  grammar and require a span and specific explanation for rejected forms.
  Mario uses the ungrouped floating literal.
  **December 15 reproduction.** Both commands failed as reported on
  `d38fd91aa4d9` after changing only line 193 in an isolated copy.
  `DecimalInt` allows single separators between digits. `Float` uses
  `DecimalDigits` throughout, including its exponent. Preserve this
  distinction and report the exact source range through both commands.
  **Candidate `1eaf49c80589`.** The file formatter, directory check
  and test discovery now identify `NoteTest.terl:193:34`, underline
  all 11 characters and explain that floating-point literals cannot
  contain underscores. JSON test output reports UTF-8 bytes 7364 through
  7374 inclusive. All four commands exited 1 without changing the file.
  The 36 lexer tests and both CLI regressions passed, including integer,
  decimal and exponent cases. See `integrated/float-locations`. Repeat
  on the pinned release.
  **Retest on `4598bb4b5fd3`.** The formatter's comma-separated binding
  test expected the old bare message. It now compares the exact message
  and source range using a real file. All 722 compiler tests in the
  selected suites passed, as did the 36 lexer tests, two CLI tests and
  the four Mario checks. See `integrated/float-locations/retest`.

- [ ] Preserve the checked tuple type of a cons head in a `when` binding.
  On 2026-12-15 the adjacent Mario Warren Chapter 4 fixture
  `trading.literature.warren.chapter04.PresentationTest.cabriolet/0`
  failed under local debug `terlc` SHA-256 prefix `a7825e18d8aa`.
  To reproduce, retain the four-element `costs` list in that function,
  add `debits <- [{dividends, cash(u, 25_000)} | costs];` immediately
  after it, then replace the opening journal's debit list with
  `[{asset, cash(u, 631_850)} | debits]`. Run
  `make TERLC=../terlan/terlan/target/debug/terlc core-warren-cycle-test`
  from Mario. Formatting and TL0006 lint passed. Test compilation reported
  `native_ir.call_profile_missing` wrapping `native_ir.expression` on
  the dividend tuple with checked type `unknown`. The expected element
  type is `{AccountNumber, StatementAmount}`. Compare with the equivalent
  explicit list in the fixture and test both an inline call and a bound
  amount. Require equal trial balances and diagnostics for incompatible
  element types.
  **December 15 confirmation on `d38fd91aa4d9`.** The unmodified
  control stopped at obsolete trait receiver syntax. After migrating
  receiver declarations in a private copy, the explicit control passed
  all 13 tests and covered 24/24 cycle declarations. The inline and
  bound variants both failed in native lowering with checked type
  `unknown` for the tuple head. Substituting an integer for the amount
  produced a source type error. See `integrated/when-cons`.
  The standalone `integrated/when-cons/mini/ConsTest.terl` reproduces
  the same failure with integer pairs. In a four-way comparison a
  single prepend succeeded and two chained prepends failed, both
  with a subsequent fallible binding and with direct consumption.
  **Candidate `9744a5270daf`.** Preserve the tuple schema from the
  checked list during specialization and use typed collection lowering
  across lexical bindings. The four standalone cases, CLI regression,
  97 focused compiler tests and 55 further collection tests passed.
  The control, inline and bound variants each passed all 13 Warren
  tests and covered 24/24 cycle declarations, including the same
  trial balance assertions. The incompatible amount still produced
  a source type error. See `integrated/when-cons/typed`. Repeat on
  the pinned release.

**2026-12-15 07:01 EET, release `579e29d90` retest.** A clean build
with Polars `166cde6` completed in 7m42s. Each of the following native
error lines is byte-identical to the corresponding `fac6832e3` failure
(SHA-256 prefixes of the complete `^error` line including newline):

| Mario command | Diagnostic | Digest prefix | Log in Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/` |
| --- | --- | --- | --- |
| `make spy-selection-build` | 128 keys across 91 templates | `433070a91f7be59` | `rev579-paired-00Uf.log` |
| `make spy-session-cost-build` | `resume` failure-union layout | `85cf6344e460df5` | `rev579-members-unO6.log` |
| `make boundary-session-backtest-test` | missing `first` layout | `eaa1eac4cdb1987` | `rev579-boundary-pOUJ.log` |

The small `failure-mini-08` probe now **passes** direct checking of all
four files together, but the native snapshot comparison still fails. The
single-module record probe also still passes source admission and fails
native lowering. See `rev-579e29d90/{failure-mini-08,record-mini-02}/`
beside `joint/`. Do not conflate source admission with native execution.
One successful four-file check does not establish an arity fix. Repeated
cold checks below show that the diagnosis depends on short-name lookup.

- [ ] **2026-12-15 — specialize nested failure payloads in the session
  member replay.** On `fac6832e3`, checking `validation/spy-session-cost/src`
  passes. `make spy-session-cost-build` fails in native IR before execution.
  The first actionable diagnostic under `native_ir.call_profile_missing`
  is `native_ir.collection_value` in the specialization of
  `SessionBacktestDriver.resume/6` emitted under `TrendReversionPopulation`.
  The expected union still contains `Named(StrategyFailure)` in the
  `session_strategy_failure_tag` tuple. The specialized constructor
  `SessionStrategyFailed(reason)` produces a different managed reference.
  The concrete opening FSM binds the failure to `SessionTargetFailure`.
  Regress the generic trait receiver returning a nested parameterized
  failure union, including the constructor in the error branch and a
  suspending caller. Both member paths lose their continuation profiles.
  Log: Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/latest-members-yNID.log`.
  **Focused reproduction without Polars, selection or the historical feed**:
  in Mario `packages/trading-backtest`, run `terlc test
  tests/trading/backtest/session/SessionBacktestDriverTest.terl --name
  resumed_member_requires_the_last_close_allocation`. Both `resume_6` and
  `resume_7` fail with the same expected and actual semantic IDs as the
  production build (log `joint/resume-01-VQ2F.log`). Exercise a concrete
  `Some(cash)`, `None`, and `Some(stale)` against one immutable close.
  The first must advance without fills; the latter must preserve the
  MISSING_TARGET and TARGET_MISMATCH variants respectively. A small
  trait-only example wrapping an enum failure inside a generic tagged
  union passed, so keep the actual driver regression in the acceptance gate.
  The separate full selection build still fails at the previously reported
  128-key budget across 91 templates (`latest-paired-u41w.log`).
  - [x] **Focused driver, December 15.** The optimized compiler from
    tree `7eb7b7db9dc2` (SHA-256 prefix `15d52861de02`) passed the
    unchanged `resumed_member_requires_the_last_close_allocation` test
    in 3m49.99s at 2,940,568 KiB peak RSS. It verified both error
    variants, zero fills and the distinct prior and resumed sequences.
    See `_validation/specialization-ownership-2026-12-15/integrated/resume`
    in the parent workspace. The cost build and replay remain separate.
  - [x] **Optimized cost build.** On the same tree the unchanged
    `make spy-session-cost-build` passed in 352.65 s at 3,755,012 KiB
    peak RSS. The member replay must still verify both paths. The
    `integrated/boundary` evidence includes the build log and manifest.

- [ ] **2026-12-15 — check contextual widening of a union payload in a
  generic snapshot comparison.** Separate from the `resume` error above.
  With release `fac6832e3`, run `terlc test tests/probe/FailureTest.terl` in
  Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/next-c8V7gK/failure-mini-08`.
  The equality `run(Device(), Initial, Some(9)) == Ok(Snapshot({Ready, 9}))`
  reaches native lowering in the test command, which expects a snapshot of the
  whole Stage union and supplies a snapshot of only the ready tuple. If
  widening is not legal, reject at type checking, not as managed-layout
  mismatch. The adjacent `failure-mini-11` pattern-matching control passes
  native testing. Separately, `terlc check tests/probe/*.terl` in
  `failure-mini-08` rejects `Snapshot[State]` at FailureTest.terl:9:124
  as arity zero despite `pub struct Snapshot[State]` (see `check.log`).
  Reconcile direct multi-file checking with native test admission.
  **December 15 isolation.** The arity error is nondeterministic. Fresh
  four-file checks failed in 7/8 trials on `fac6832e3` and 4/8 on release
  tree `7eb7b7db9dc2`. Renaming only `Snapshot` to `StagedRecord` in the
  probes passed all 16 checks. Two std.vm modules export a nongeneric
  `Snapshot`. The kind checker falls back to the first short-name match
  in an unordered alias map for imported structs. Check the resolved
  import, including a renamed import and an invalid arity.
  On the latter compiler, `failure-mini-08` still fails native lowering
  and `failure-mini-11` passes. A single-file comparison of a full
  `Sample[Stage]` to `Sample({Ready, 9})` fails in both operand orders
  and for inequality. Supplying the full Stage as the constructor input
  passes. Keep invalid payloads rejected. Reproduction inputs and logs
  are in `_validation/specialization-ownership-2026-12-15/integrated`
  in the parent workspace.
  - [x] **Direct checking on tree `57d3ef85750e`.** Resolving imported
    constructor arity and variance from the provider passed all 12 fresh
    four-file checks of the original probe. The 87 import tests include
    the original and renamed forms with both valid and invalid arity.
    The wider type checker passed 1,092 tests. The normally ignored
    collection contract sweep passed separately on the same test binary.
    See `import-kinds` in the evidence root. The native comparison still
    needs an independent fix.
  - [ ] **Distinguish literal construction from stored values.** With a
    generic call on one side, a fresh constructor in the opposite tagged
    tuple lacks the context retained for a concrete return signature.
    Supplying that context before specialization passed the original
    example, both operand orders, inequality and a renamed struct. The
    three incompatible payload probes still failed type checking.
    Binding the narrower constructor first in a local still produced
    `native_ir.operator`. Preserve the stored value's actual layout and
    require a valid conversion or a source diagnostic. See
    `native-comparisons` in the same evidence root.
    Tree `6f286cfa187c` passed both native reproducers
    (`failure-mini-08` and `failure-mini-11`) and the Rust regression
    for fresh constructors. On top of it, tree `793a5aea4936` passed
    the stored-value comparison, both operand orders, inequality, a
    different tag and reuse of the original narrower local. It converts
    the matching field at the comparison site without invoking the
    constructor again. The CLI matrix passed 25 valid cases and rejected
    all five invalid ones with `type_mismatch`. See
    `native-comparisons/stored`. Repeat on the integrated receiver build.

- [ ] **2026-12-15 — check imported fixture record layout in native tests.**
  On `fac6832e3`, `make boundary-session-backtest-test` reports
  `native_ir.field_layout` for `bars.first` in `session_plan/10`, reached
  through both first and second plans. Checking the test and its two
  fixture files together passes. The receiver `BoundarySessionBarFixture.bars`
  returns `Option[BoundarySessionBars]`, an exported three-field record
  alias, destructured as `Some(bars)` in a `when`. The original consumer
  imported the receiver, not the returned alias. Adding the explicit
  `BoundarySessionBars` import in a fresh build produced a byte-identical
  error line (`alias-boundary-ncbg.log`), ruling out the missing import.
  Log: Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/latest-boundary-IYZX.log`.
  The much smaller `make boundary-session-bars-test` first fails in the
  provider's private `active_bars/9`: `native_ir.collection_value` cannot
  lower a map cast to the record alias `ActiveSessionBars` inside `Some`
  (`joint/bars-01-Oc5b.log`). No simulator or strategy is required.
  **Minimal native regression** on the same release (<3 seconds):
  in a dependency-free package with namespace `probe`, run
  `terlc test tests/probe/RecordTest.terl`. This single module produces
  `native_ir.field_layout: managed field first has no admitted layout`
  in `keeps_first_and_second/0`. Direct source checking passes.
  No imported record, generic receiver,
  user-defined struct, or `when` is necessary. Expect one passing test.

  ```terlan
  module probe.RecordTest.
  import std.core.Option.{None, Option, Some}.

  type Pair = {first: Int, second: Int,}.

  pair(a: Int, b: Int): Option[Pair] ->
      Some({first: a, second: b}).

  @test
  pub keeps_first_and_second(): Bool ->
      case pair(1, 2) {
          None -> false;
          Some(both) -> both.first == 1 and both.second == 2
      }.
  ```

  **Isolation on December 15.** Removing just the trailing comma in
  `Pair` made this test pass on `fac6832e3`. The imported three-field
  case also passed after removing its trailing comma, with no new import.
  Tree `c0106ef51055` includes the queued CoreIR keyed-container fix
  and passed all five controls, including the original comma spellings.
  Retain both forms. The earlier keyed-alias finding was verified on a
  development tree and its change has yet to reach main. Controls are
  in the parent workspace under
  `_validation/specialization-ownership-2026-12-15/aliases`.
  - [x] **December 15 optimized retest.** On tree `7eb7b7db9dc2`,
    all five alias controls and the unchanged
    `make boundary-session-backtest-test` passed. All three tests passed
    in 212.82 s at 3,122,768 KiB peak RSS with 8/8 declarations covered.
    This includes the batch comparison against explicit minute transitions
    at both closes. See `integrated/boundary` in the same evidence root.
  - [ ] **Committed-HEAD parity, December 15.** Optimized `1638bef06`
    with Polars `166cde6` still stops before coverage. From Mario run
    `bash build/spy-latest.sh make boundary-session-bars-test`:
    `native_ir.collection_value` on the `ActiveSessionBars` cast in
    `active_bars/9`. Separately run `bash build/spy-latest.sh make boundary-session-backtest-test`:
    `native_ir.field_layout` rejects managed field `first` in `session_plan/10`
    underneath `native_ir.call_profile_missing`. Recheck both unchanged
    after integrating the keyed-alias fix; this is not evidence against
    the zero-field coverage fix. Mario logs under
    `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/`:
    `latest-boundary-1638bef06-fjxd.log`, `latest-boundary-runner-1638bef06-5Yv1.log`.
  - [ ] **Keep constructor calls observable in coverage.** The optimized
    bars target passed both test bodies but missed the zero-field
    `BoundarySessionBarFixture` constructor, giving 7/8 declarations.
    The isolated test-owned empty fixture gives 1/2. Its generated adapter
    directly constructs the record. A field-bearing control calls the
    implementation and reaches 2/2. Retain the 100% gate and check an
    unused declaration as a negative control. See `coverage` in the same
    evidence root.
    On isolated tree `6f286cfa187c`, keeping zero-field constructor calls
    passed both unchanged bars tests with 8/8 declarations and all four
    positive controls with 2/2 each. The negative control failed at 3/4
    with only `other/1` uncovered. Repeat on main after integration.

- [x] **2026-12-15 — verify the Comrak 1.4 release build after the staged
  Markdown changes land.** Clean export of HEAD `89a1e8b19` fails with
  Rust E0507 at `crates/terlan/src/html/markdown_render.rs:35:42`:
  matching `NodeValue::Heading(heading)` moves a non-Copy `NodeHeading`
  from `Ref<Ast>`. The development checkout already has a staged change
  in this file; the failure is for the committed snapshot, not that edit.
  Reproduce with a fresh target: `cargo build --locked --offline --release
  -p terlan --no-default-features --features native-codegen,postgres-libpq
  --bin terlc --bin terlan-vm --bin terlan-native-worker`. Verify rendered
  heading behavior and all three binaries before retrying the SPY runner.
  Log: Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/rev-89a1e8b19/cargo.log`.
  The staged tree `92c9d2505e9d0619594dfc943ee9d0793b4d0ee5` subsequently
  built all three binaries in a clean target in 11m28s (Mario log
  `target/goal-continuation-2026-12-14/spy-QtYF7l/next-c8V7gK/cargo.log`).
  That tree is now commit `fac6832e3`. Its release compiler passed
  `static check` and `static emit` on the site and produced the
  focusable `a-small-module` heading and fragment link. In a disposable
  copy, two equivalent headings with different Markdown emphasis kept
  their respective formatting, distinct ids and matching links.
  [Pages](https://github.com/terlan-lang/terlan/actions/runs/49463089329)
  passed. The parent workspace contains the tool hashes, output fragments
  and replay steps under `_validation/dependencies-2026-12-15/site` and
  its parent README.

- [ ] **2026-12-15 — guard relocated Cargo caches against stale development
  binaries.** Mario copied the isolated `72cd02987` release target into
  a new checkout exported via `git archive ec8fce558`. Cargo reported
  completion in 0.34 s and the compiler digest remained `f2b7db5337d1`.
  The changed Rust sources retained Git timestamps (05:13:11 EET)
  earlier than the preceding build. This is a build-provenance hazard,
  not a language defect. The cached candidate was discarded before use.
  In isolated validation, use a clean target or rebuild all changed
  local crates and verify compiler, VM and worker fingerprints. A new
  source revision plus a successful Cargo exit alone is insufficient.
  Logs: Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/rev-ec8fce558/`
  (`cargo.log`, `discarded-cache.sha256`, `fresh.log`).

- [ ] **2026-12-15 — production SPY selection CLI blocked by the same
  specialization budget, not only the rolling regression.** Built the
  release toolchain from clean HEAD `72cd029876abd1462812b18c125ad8cd0bb57b9c`
  (terlc SHA prefix `f2b7db5337d1`, VM `2690eeaa5d6a`, worker
  `787d33edc215`), Polars `166cde6`. The original explicit-receiver
  source passes checking. The optimized VM build fails in 2m15.75s,
  2,766,296 KiB peak RSS: `native_ir.generic_budget` in
  `trading_session_selection_runner.SpyControlReplay`. 0 earlier bodies,
  128 keys across 91 templates, largest count three (`SessionSwarmRunner.rank`).
  Chain starts at `run -> evaluate_path -> observe_path` and ends with
  `SessionBacktestDriver.close -> ClosedSessionBacktestState.$constructor_call_ClosedSessionBacktestState_2
  -> ClosedSessionBacktestState.$constructor_ClosedSessionBacktestState_0`.
  Rejected key starts with the expanded `awaiting_first_open` union, one
  prior key for that constructor. Compare nominal and expanded keys;
  no assumption that this is infinite recursion. This prevents timing
  both population sizes on the same current VM. Do not omit the
  controller or disable specialization safeguards to make the gate pass.
  **Rechecked on release build `ec8fce558`** (compiler `64a533ae31f4`,
  VM `726c4c6d6538`, worker `652b21a48911`): same module, 128 keys
  across 91 templates, 3m01.17s. See `joint/ec-paired-9ZRe.log`
  under the same Mario evidence root. The separate data-only admission
  benchmark builds; it does not exercise the blocked controller.
  **December 15 controlled comparison.** Release compiler `fac6832e3`
  reproduced the 128-key failure on the original explicit-receiver source.
  Candidate tree `292c5e821f3c` charged bodies to each defining module
  within the consumer. Both passes admitted 130 bodies from 21 modules,
  with at most 14 from one module. The 129-body single-provider control
  still failed at 128. The build then stopped after 340.33 s with
  `native_ir.call_profile_missing`. Five nested `native_ir.collection_value`
  errors involve the optional constructors in `SessionBallot` and
  `StrategyFailure` in `SessionBacktestDriver.resume/6`. The admission
  fix alone does not qualify this CLI. See workspace evidence
  `_validation/specialization-ownership-2026-12-15/candidate/original.log`.
  - [ ] **Mario: compose a case-valued RHS before lowering a refutable
    when binding, December 15.** Optimized Terlan `0b617757c`, Polars
    `166cde6`, Mario snapshot `7da70f5ba5fc`. From Mario root,
    `bash build/spy-latest.sh make evaluation-control-test`: the path-length
    suite passes 3/3, then the control efficiency fixture fails before
    execution with `native_ir.suspending_case_scrutinee`: structured case
    scrutinee was not composed before pattern lowering in
    `trading.evaluation.control.ControlSchedule.follows/9`. Source check
    passes: `bash build/spy-latest.sh bash -ec 'cd packages/trading-evaluation && "$TERLC" check tests/trading/evaluation/control/ControlEfficiencyEvaluationTest.terl'`.
    See `packages/trading-evaluation/src/trading/evaluation/control/ControlSchedule.terl:136`.
    Inside a recursive receiver's `when`, the RHS of `Some(path) <- case member`
    returns either `Some(reward.funded.strategy_path())` or the result of
    recursive lookup `member_path(owner, reward.members)`. The next binding
    destructures `path.values`. Preserve both the successful payload and
    the missing-member fallthrough. Add a domain-neutral regression with
    direct, found and missing branches; then verify the original fixture.
    Evidence in Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/`:
    `member-training-0b617757c-CioF.log`, `training-source-0b617757c-gVgi.log`.
    This is a separate gate from the already staged SPY runner, which
    predates the new training-ledger check.
    Retested on optimized `2691eeeb5` with Polars `166cde6`: the source
    check passes and the first suite passes 3/3, but the native control
    suite still fails at the same `ControlSchedule.follows/9` case RHS.
    See `training-2691eeeb5-RZp3.log` and the `CONTROL_SOURCE_OK` marker
    in `isolate-2691eeeb5-juwS.log`. The SPY runner on this revision and
    the native control suite both use Mario snapshot `be33982f4159`,
    which includes the member audit.
    **Reduced reproduction, optimized `4a2f429b4`.** In Mario run
    `bash build/spy-latest.sh make -k spy-receiver-projection-test validate-managed-case-scrutinee`.
    The second target fails independently of the missing-helper defect.
    In `validation/managed-case-scrutinee/tests/managed_case_scrutinee/`,
    `ManagedCaseScrutineeTest.terl` (two direct fallible calls) passes.
    `SelectedPayloadTest.terl` passes source checking but fails native
    compilation in 0.80 s (76,372 KiB RSS). Its receiver binds
    `Some(selected) <- case requested` with one immediate Some and one
    recursive lookup. Preserve both the selected value across rows and
    the negative case where only the second row lacks the requested key.
    Same log directory: `selected-11a6cc3aa-wiCb.log` (queued before
    HEAD advanced, actual stamped compiler `4a2f429b4`), and
    `diagnostics-4a2f429b4-btTV.log`.
    Tree `b0f405dce74f` passed 103 compiler tests. A small fixture without
    trading dependencies reproduced the error. Giving the nested
    scrutinee a lexical binding allowed both immediate and recursive
    branches to resume at the same pattern. The regression checks the
    direct branch, a later match, a missing key and a mismatched value.
    Test-profile CLI `87db39ac6ca0` passed the unchanged fixture. Mario
    snapshot `7da70f5ba5fc` stopped earlier on the repeated `Validate`
    owner. Removing 672 redundant owner arguments in an isolated copy
    let the original control target pass 3/3 and 14/14 tests. The 19/19
    and 86/86 coverage counts used the existing declaration inventory.
    Test-profile CLI `ccf172652265` passed the unchanged Mario target
    `make validate-managed-case-scrutinee` (3/3), including the missing
    key on the second row. With corrected coverage, the migrated control
    still passed 17 tests and covered 19/19 and 86/86 declarations.
    Recheck the application on the release toolchain before closing.
    See `branch-result/mario-scrutinee` and `receiver-coverage/candidate/control.log`.
  - [ ] **Mario committed-HEAD parity, December 15.** Optimized
    `f4d28a706` (terlc SHA-256 prefix `a4124a37075c`, Polars `166cde6`)
    clears the provider budget but still fails `make spy-selection-build`
    after 6m58.46s: five nested `native_ir.collection_value` errors in
    `SessionBallot` and specialized `SessionBacktestDriver.resume/6` under
    `native_ir.call_profile_missing`. The independent
    `make spy-session-cost-build` isolates one collection failure in
    `resume_46/6` retaining `Named(StrategyFailure)` for `SessionStrategyFailed`.
    Verify both after integrating the remaining candidate fixes. From Mario,
    prefix each make command with `bash build/spy-latest.sh`. Logs in
    `mario/target/goal-continuation-2026-12-14/spy-QtYF7l/joint/`:
    `latest-f4d28a706-U6h1.log` and `latest-cost-f4d28a706-NUuj.log`.
  - [ ] **Mario population recheck, December 15, optimized committed
    `b981bd37b` + Polars `166cde6`.** From Mario run
    `bash build/spy-latest.sh make -k spy-receiver-projection-test validate-managed-case-scrutinee`.
    Both still fail: `native_ir.unresolved_call` on
    `projection_consumer.Replay.projection_provider.selection.Path.accounts/2`
    and `native_ir.suspending_case_scrutinee` on the nested fallback/lookup.
    This checks committed HEAD, not uncommitted compiler work. Source checks
    pass for the four-member runner and ClassicPopulationTest. Logs in the
    same directory: `population-latest-b981bd37b-heMI.log` and
    `classic-source-b981bd37b-WwUB.log`.
  - [ ] **Imported Validate receiver lookup differs between check and test**
    **Revision boundary:** Mario's launcher builds committed HEAD. The
    receiver inference fix is local, not in b981bd37b. Arity and lookup
    failures below are pre-fix observations, not evidence of failure of
    the local fix. Mario now consistently uses inferred owners: all 939
    Validate implementations have an explicit receiver matching the full
    target, including generic targets and the private TestArtifact fixture.
    Full post-migration retry (`owners-train-b981bd37b-UzAy.log`):
    `bash build/spy-ml-latest.sh make -j1 spy-policy-train` passed all
    helper and data digest checks. The first gate, spy-opening-range-test,
    stopped before execution: 8 Validate owner arity errors (Price,
    Quantity, InstrumentId, Timestamp, OhlcvBar, SessionOpened,
    SessionClosing, SessionClosed) and 34 downstream lookup diagnostics.
    No optimizer update. Retry that gate first on a committed compiler
    with receiver inference, then run the complete training command.
    Paired holdout follow-up on the same pre-fix b981bd37b: the
    isolated attribution suite passes six native tests, 15/15 declarations
    (`contrast-b981bd37b-wwDB.log`). AllocationHoldout, AllocationReplayTest
    and SpyEvaluation checks still report unresolved execute_session,
    start, step and AllocationRule.choose followed by Dynamic field errors
    (`contrast-full-b981bd37b-hfwF.log`). Retest after inference lands;
    these cascading diagnostics are not independent evidence of a new defect.
    Pre-fix comparison after the owner migration: allocation Main check
    reports missing SessionSwarmRunner[MixedUniverse].start/4 (line 116)
    and Validate.validate (172). AllocationPhaseTest checks successfully
    in the same stage (`failure-source-b981bd37b-zHdh.log`). The nested
    generic failure receivers pass both native tests, 2/2 declarations
    (`rollout-failure-b981bd37b-FUOx.log`). Recheck the full runner on
    the first committed compiler with owner inference.
    Subsequent migration applied the same rule to 156 more implementations
    and 273 bounds. Static arity audit: 57 declarations, 1,107 implementations,
    275 bounds. No trait declaration or independent parameter was removed.
    The small Mario `validation/generic-export-order` case now also runs
    `tests/validation/generic_order/ReceiverOrderTest.terl` to check explicit
    and inferred calls through the combined Opening + Session bound. The
    pre-fix b981bd37b rejects the two inferred owners during both source
    and native checks (`owners-b981bd37b-zGQL.log`,
    `owner-native-b981bd37b-aY8f.log`). Keep the generic declaration
    `trait Validate[T]`, but spell its bound `[T: Validate]`. After landing
    the fix, re-run the native gates on the new committed revision before
    classifying any remaining lookup failures as independent defects.
    (Mario, same optimized `b981bd37b`, December 15). Run
    `bash build/spy-latest.sh make spy-classic-test`. After 13.34s the test
    compiler reports four `no impl for trait method Validate.validate`
    diagnostics, two each on `trading.control.ControlTarget` constructors
    at 35:5 and 61:5. The first checks InstrumentId and Timestamp, both
    with public `impl Validate for ...` in trading-core. The same staged
    compiler accepts `terlc check tests/validation_boundary_session/ClassicPopulationTest.terl`
    in `validation/boundary-session-moving-average`. Check provider closure
    and trait lookup in test mode before assuming a missing implementation.
    Logs alongside the preceding entry: `classic-native-b981bd37b-vzAD.log`
    and `classic-source-b981bd37b-WwUB.log`. No fixture assertions ran.
    **Narrower reproduction:** in Mario run
    `bash build/spy-latest.sh bash -ec 'cd packages/trading-strategies-price; "$TERLC" check tests/trading/strategy/price/channel_breakout/LongChannelStrategyTest.terl; "$TERLC" test tests/trading/strategy/price/channel_breakout/LongChannelStrategyTest.terl --coverage-source src/trading/strategy/price/channel_breakout/LongChannelStrategy.terl --coverage-threshold 100'`.
    Check passes but test emits the underlying arity diagnostic on
    `OhlcvBar.terl:93` (`Validate` expects 1 argument, found 0) alongside
    18 missing-implementation errors. Mario is partway through the receiver
    migration: `Validate[T]` declaration, shortened `impl Validate for OhlcvBar`,
    and other providers still using the full form. Treat this as release
    compatibility plus provider diagnostics, **not** evidence that a correctly
    migrated program fails on the receiver-aware candidate. Recheck after
    integration. Log: `long-channel-b981bd37b-qGf8.log`.
    The paired gate is now `bash build/spy-latest.sh make -k spy-channel-test spy-swing-test`.
    On the same committed build both stop before assertions (6 arity and
    40 missing-impl diagnostics combined). The population package source
    check and SwingWindowTest file check both pass. See
    `price-adapters-b981bd37b-pZcf.log` and `swing-owner-b981bd37b-vrdw.log`.
    The seven-account integration case also reproduces: run
    `bash build/spy-latest.sh make spy-price-population-test` on `b981bd37b`.
    Package, fixture and CLI source checks succeed; native test compilation
    stops on four missing Validate implementations at ControlTarget:35/61.
    Logs: `seven-check-b981bd37b-TNFn.log`, `seven-test-b981bd37b-k2KS.log`,
    `seven-cli-b981bd37b-8cRm.log`. No historical data required for this fixture.
    A direct `terlc check src/trading/backtest/adaptive/SessionStrategyBar.terl`
    in `packages/trading-backtest` fails at line 91 (the receiver validates
    an OhlcvBar, SessionOpened and SessionClosed). The adjacent
    SessionMemberReplay file passes. This reproduces the missing provider
    diagnosis without compiling a test: `seven-provider-b981bd37b-lDxf.log`.
    **Full runner, December 15**: `bash build/spy-latest.sh make spy-selection-build`
    (Terlan `b981bd37b`, Polars `166cde6`) passes the SPY input hashes,
    calendar and CLI source check. The optimized application build stops
    after 27.92s on `SelectionProgress.terl:20` with `no impl for trait
    method Validate.validate` for `close: Timestamp`. This is before
    lowering and replay. See `price-build-b981bd37b-TTcv.log`.
    Smaller statistics-facing reproduction on the same revision:
    `bash build/spy-latest.sh make spy-overlap-test` reports the arity
    error directly at `Timestamp.terl:17` and five missing Validate calls
    in EvaluationCurvePoint and EvaluationCurve. The fixture source check
    passed before test compilation: `overlap-test-b981bd37b-oaR0.log`.
    The exposure-matching fixture also isolates this discrepancy. On
    `b981bd37b` source checks pass, but `bash build/spy-latest.sh make spy-passive-match-test`
    fails at `Timestamp:17` and `UnitIntervalRate:26` (arity) and
    `EvaluationCurve:158/222` (missing Validate); see
    `match-test-b981bd37b-IVLn.log`. Assertions did not run.
    The expanded SPY population reproduces the same source/native
    discrepancy (Terlan `b981bd37b`, Polars `166cde6`, 2026-12-15).
    `bash build/spy-latest.sh make -k spy-universe-test spy-allocation-test`
    fails before assertions despite successful checks of both test roots.
    Missing `Validate.validate` at ControlTarget:35/61 and
    ParabolicSarStrategy:82 (`universe-test-b981bd37b-Xc5x.log`), and at
    AdaptiveMembership:130/157 and BacktestRunState:190
    (`allocation-mask-b981bd37b-I4sc.log`). `make spy-selection-build` in
    the same latest-build wrapper passes runner source checking but fails
    on SelectionProgress:20 (`session-all-b981bd37b-Z3sF.log`). Recheck
    all three paths after receiver-owner trait migration; no native SPY
    training evidence can be produced by these failed builds.
    Additional Mario reproduction on the same revisions: both the intraday
    runner and its test root pass source checking. Running
    `bash build/spy-latest.sh make spy-intraday-test` stops before assertions
    at Price:32/47 (Validate arity 1 vs 0) and BacktestRunState:190
    (missing Validate.validate), log `minute-b981bd37b-lqoC.log`.
    `bash build/spy-ml-latest.sh make spy-policy-train` still stops in the
    universe prerequisite at ControlTarget (`full-retry-b981bd37b-yQFo.log`).
    With all four intraday FSMs in the fixture, source check again passed;
    native test reported missing Validate.validate at SessionReplayBar:22/43
    and BacktestRunState:190 (`four-clocks-b981bd37b-TwwL.log`).
    With causal daily setup and eligible-trade minute fixtures, source
    checks passed for the runner, intraday suite and universe suite
    (`sparse-minute-b981bd37b-P0CL.log`). The historical path
    `bash build/spy-ml-latest.sh make -j1 spy-thrust-shadow` passes source
    checks on SpyThrustReplay and Main plus both data fingerprints, then
    fails in spy-intraday-test with Validate arity/lookup diagnostics
    at CompletedBarWindow:25/43/70/86/87 and BacktestRunState:190
    (`thrust-market-b981bd37b-6Wu2.log`). No historical execution.
    Range Projection on the same compiler: direct source checks of
    RangeProjectionHorizon:72 and RangeProjection:22 miss Validate.validate
    while the importing RangeProjectionTest source passes. Its native test
    rejects omitted-owner Validate implementations including InstrumentId,
    Price, OhlcvBar and CompletedBarWindow (`projection-b981bd37b-dVtc.log`,
    `range-checked-b981bd37b-Mbv6.log`). Shared SpyIntradayReplay and Main
    source checks and SPY input hashes pass, but
    `bash build/spy-ml-latest.sh make -j1 spy-projection-shadow` stops in
    spy-intraday-test at BacktestRunState:190 before any model executes
    (`project-market-b981bd37b-kljb.log`).
    Funded switching reproduces on the same compiler: IntradayMandate,
    IntradayMandateTest and SessionAllocationTest pass individual checks,
    but a standalone native test of
    `validation/boundary-session-moving-average/tests/validation_boundary_session/IntradayMandateTest.terl`
    stops before assertions at ControlTarget:35/61 and BacktestRunState:190
    (missing Validate.validate; `funded-check-b981bd37b-umTR.log`).
    Exposure-budget reuse: IntradayOffer and StrategyContributionAdmissionTest
    source checks pass (`intraday-offer-b981bd37b-42zI.log`). Native
    StrategyContributionAdmissionTest stops at BasisPointRate:31/50,
    InstrumentId:24 and Timestamp:17 (Validate arity 1 vs 0). The extended
    IntradayMandateTest checks but native lookup still fails for
    BacktestRunState and ControlTarget (`risk-gate-b981bd37b-dL9B.log`).
    The 15-member SPY training gate reproduces this before training:
    MixedUniverse, AllocationBallot and both runner entry points check,
    but native SessionUniverseTest reports missing Validate.validate at
    ControlTarget:35/61 and ParabolicSarStrategy:82
    (`mixed-train-b981bd37b-WIhA.log`). With cadence-aware features, the
    mixed fixture, daily control, policy, training and evaluation roots all
    check; the same native gate fails at AdaptiveMembership:130/157 and
    BacktestRunState:190 (`mixed-v2-b981bd37b-N7xk.log`).
    Per-slot credit audit: AllocationPolicyTest and the training Main both
    pass check; native spy-policy-test still rejects Timestamp:17 for
    omitted Validate owner before assertions (`participation-check-b981bd37b-cLp5.log`).
    Observed opening range: OpeningRangeMachineTest checks but test rejects
    Validate arity on Price:32, OhlcvBar:93 etc. (`orb-window-b981bd37b-DccD.log`).
    Direct check of OpeningRangeStrategy fails at on_bar:118 with missing
    Validate.validate (`orb-integrate-b981bd37b-6lz8.log`), while its consumer
    IntradaySessionTest checks both SessionOpeningFsm setup types. Native
    spy-intraday-test fails on CompletedBarWindow and BacktestRunState:190
    before dispatch (`orb-consumer-b981bd37b-k0RH.log`).
    IntradayMandateTest and allocation runner Main check with the new
    opening-range shadow; native mandate test fails at BacktestRunState:190
    (`orb-shadow-b981bd37b-yFR6.log`). The minute-clock fixture also checks;
    make spy-opening-range-test reproduces the Price/OhlcvBar lookup and
    arity failures above (`orb-clock-b981bd37b-T9Nl.log`).
    Frozen attribution: AllocationReplayTest and SpyEvaluation check.
    Combined native `bash build/spy-ml-latest.sh make -j1 spy-allocation-test`
    now names both Validate and trading.model.artifact.ModelArtifact as
    matching traits for validate/0, but cannot resolve the receiver on
    Timestamp, StockTypePortfolio, InstrumentPlanningMark, RiskState, or the
    instrument union. Diagnostics at AdaptiveMembership:130/157 and
    BacktestRunState:190, before any test (`holdout-net-b981bd37b-kAjO.log`).
    Compare with the single-root missing Validate.validate diagnostic above;
    the second trait name alone does not establish an ambiguity as the cause.
    Roster v3 (16 strategies): IntradayMandateTest, SessionUniverseTest,
    trading_allocation_runner.Main and SpyEvaluation all pass check. Both
    SPY input digests pass. `bash build/spy-ml-latest.sh make -j1 spy-policy-train`
    fails in spy-opening-range-test at OhlcvBar:93/94, Price:32/47,
    Timestamp:17, InstrumentId:24 and Quantity:17 before training with the
    same arity and receiver errors (`roster16-b981bd37b-7Edt.log`).
    Same-roster AllocationRule comparison: LastProfitable, AllocationReplayTest
    and generic AllocationHoldout check directly (`rule-source-b981bd37b-7ZYW.log`).
    Native spy-allocation-test still fails on AdaptiveMembership:130/157 and
    BacktestRunState:190 (`same-roster-b981bd37b-1gAt.log`); the evaluation
    and application roots check, while spy-policy-test still rejects
    Timestamp:17 on Validate arity (`rule-control-b981bd37b-QehD.log`).
    Typed replay split: TrainingSessions, EvaluationSessions and the
    boundary fixture check. Main, SpyEvaluation and SpyIntradayReplay
    check after the handoff refactor. Training still stops before native
    assertions in spy-opening-range-test on the same five core types
    (`split-fit-b981bd37b-NDeV.log`, b981bd37b).
    Separate tooling finding (Mario-side, not a Validate fix): checking
    provider revisions only around a long make command permits stale ML
    execution before drift is reported. Mario now checks provider sources,
    selected helpers and revisions at launch and before releasing output;
    its staging regression covers drift, failed runs and private cache
    cleanup (`bash tests/spy-ml-latest.sh`, simulated helpers).
    Real helper rebuild on b981bd37b: ndarray da714c6 (41s) and PyTorch
    ddcfb8c (3m55s) passed admission; retained helper snapshot 136 MiB
    vs 906 MiB previously. Temporary project cleanup verified after both
    failure and success. `bash build/spy-ml-latest.sh make spy-ml-provider-test`
    passed 6 ndarray statistics and 4 PyTorch sampling/gradient/optimizer
    tests (`native-ml-gate-b981bd37b-2PFL.log`). Mario policy source checks;
    training still fails on Validate before replay (`real-providers-b981bd37b-73Wx.log`).
    These results do not indicate a provider failure.
    Mario snapshot finding (b981bd37b / PyTorch ddcfb8c, LibTorch CPU):
    `pytorch.View.detach_copy` on an Adam-updated trainable leaf can
    retain an autograd edge. Scoring with the copy and differentiating
    triggers `native_cpp_exception: derivative for aten::detach_copy is not implemented`
    (`mask-adam-b981bd37b-OYhz.log`). This is an application assumption,
    not evidence that the binding diverges from ATen. Document in the
    provider that independent inference storage requires both detachment
    and copying; retain exact operator semantics. Suggested regression:
    snapshot a leaf before and after Adam using `parameter.detach()` then
    `view.clone()`, release the view, optimizer and leaf; assert both copies
    are gradient-free and the first did not change with the optimizer.
    Mario reproducer: `bash build/spy-ml-latest.sh make spy-logits-test`
    (full_roster_accumulates_across_masks_before_one_adam_step).
    Follow-up on b981bd37b / ddcfb8c: independent detach-then-clone snapshots
    passed before and after Adam. A full-length synthetic sweep of 1,507
    decisions (alternating 17 and 2 actions, seeded sampling, reconstruction
    and gradient verification) passed the analytical gradient check. Staged
    `/usr/bin/time -v make -j1 spy-logits-test`: six tests, 12/12 declarations,
    52.34 s wall, 147,932 KiB max RSS, 195,389 voluntary context switches
    (`seeded-replay-b981bd37b-VeuD.log`). Includes tool admission and test
    compilation under concurrent load, not historical replay or isolated
    kernel timing. Profile small tensor boundary calls before scaling to
    many rollouts; this measurement does not establish a compiler defect.
    Progress fixture on b981bd37b: AllocationPhaseTest and allocation
    Main pass check, but `bash build/spy-ml-latest.sh make spy-allocation-progress-test`
    stops at Timestamp:17 with the same Validate arity issue before
    exercising reporting cadence (`phase-b981bd37b-ABSR.log`).
    Holdout comparison follow-up (b981bd37b): SpyComparatorTest and
    SpyEvaluation pass source checks, but both
    `bash build/spy-ml-latest.sh make -j1 spy-comparison-test` (first
    prerequisite ReturnDrawdownComparisonTest) and standalone native
    SpyComparatorTest stop on SignedBasisPoints.terl:20:1, inferred
    Validate owner rejected as arity 0 vs 1. Logs
    `compare-b981bd37b-2sbJ.log`, `comparison-row-b981bd37b-42QK.log`.
    Checkpoint v2 follow-up: individual checks for SpyCheckpointTest
    and allocation Main both pass on b981bd37b. The native gate below
    still stops at Timestamp:17 before the changed-source rejection
    regression executes (`source-pin-b981bd37b-Rsg6.log`).
    Additional impacted gate on b981bd37b:
    `bash build/spy-ml-latest.sh make -j1 spy-checkpoint-test` fails before
    running the checkpoint admission test at Timestamp.terl:17 (Validate
    arity 1 vs 0). FittedSpyAllocation and runner Main pass source checks
    (`restore-source-b981bd37b-GygC.log`). The independent native
    `spy-weights-test` passes both TNXP round-trip and rejection tests.
    This is the same outstanding Validate migration, not a packet defect.
    Native cache provenance finding (Mario build pipeline, not a compiler
    diagnostic): the CPU SDK's libtorch.so facade alone is insufficient
    for helper identity. The ddcfb8c helper's ELF NEEDED entries include
    libtorch_cpu.so, libc10.so and libshm.so. Mario now hashes SDK headers
    and libraries, checks search-path priority and rechecks before publication.
    Regressions in tests/spy-ml-latest.sh cover mid-build header and mid-run
    CPU library changes, wrong search paths, missing libc10 and stale
    allocation sources/executables. Apply the same distinction to upstream
    native cache keys that rely solely on the facade or installation path.
    Mario's isolated `bash build/spy-ml-latest.sh make spy-policy-test`
    also fails at Timestamp:17 (Validate arity 1 vs 0), before executing
    gradients. The policy and fixture individually pass source checks
    (`policy-fixed-b981bd37b-fLKl.log`). The training runner source root
    file passes (`training-entry-b981bd37b-25uA.log`); full gate log
    `train-pass-b981bd37b-HZU2.log`. Reproduction:
    `bash build/spy-ml-latest.sh make -k -j1 spy-policy-train`. The
    application directory check passes, but the optimized build reports
    four missing Validate implementations at BacktestRunState:190.
    No optimizer step occurred. Do not attribute this to LibTorch.
    Session allocation follow-up (optimized b981bd37b, Polars 166cde6):
    checking SessionAllocationTest.terl succeeds, then
    `bash build/spy-latest.sh make session-allocation-test` fails before
    assertions at SessionMemberCounts.terl:65:5, "no impl for trait
    method Validate.validate" on the explicit Validate[SessionMemberCounts]
    receiver declaration. Its body calls validate on identity and the
    optional first-eligible timestamp. See `trace-b981bd37b-ItjW.log`.
    Frozen evaluation follow-up on the same revisions: source checks
    pass for the matched comparison and holdout runner
    (`holdout-app-b981bd37b-E8su.log`), split fixture and pinned dates
    (`holdout-final-b981bd37b-pn2H.log`), detached policy
    (`frozen-b981bd37b-trUX.log`), and reward reconciliation, rollout,
    and training entry (`reconcile-b981bd37b-zMA8.log`). Native tests
    still stop at AdaptiveMembership:130/157, BacktestRunState:190 and
    Timestamp:17, before any new assertions. Recheck with
    `bash build/spy-ml-latest.sh make -k spy-policy-test spy-allocation-test`.
    Both used the matching installed std tree; calendar and native reader
    gates passed 16 tests (`prefix-f4d28a706-3r6k.log`). Disregard the
    detached-tool `Var(None)` diagnostic in `latest-f4d28a706-UPc6.log`.
    Optimized `1638bef06` with Polars `166cde6` passed the selection
    source check but reproduced the five nested collection failures in
    `SessionBallot` and `SessionBacktestDriver.resume/6` during runner
    compilation (7:08.81, 4,888,092 KiB peak RSS). No timing replay
    launched. Same evidence directory: `latest-1638bef06-R5JW.log`.
    **December 15 focused discriminator, `0b617757c` / Polars `166cde6`.**
    From Mario, `bash build/spy-latest.sh make session-replay-valuation-test`
    passes 2/2 tests (5/5 declarations), while
    `bash build/spy-latest.sh make session-trade-fitness-test` fails before
    execution. The sole nested `native_ir.collection_value` in
    `SessionBacktestDriver.resume_45/6` still expects `Named(StrategyFailure)`
    in the strategy tag payload; seven `native_ir.call_then` failures
    propagate through `execute_next_session`, `execute_prior` and
    `advance_close`. This reproducer does not need the four-member grid or
    the new member training audit. Same directory: `ledger-native-0b617757c-NOKW.log`.
    Confirmed on optimized `2691eeeb5` / Polars `166cde6` using
    `bash build/spy-latest.sh make session-trade-fitness-test`:
    `resume_45/6` still retains `Named(StrategyFailure)` (one collection
    mismatch and seven downstream `call_then` errors before test execution).
    Same directory: `isolate-2691eeeb5-juwS.log`.
    Optimized `4a2f429b4` / Polars `166cde6` still fails in
    `resume_45/6` with the same unresolved `Named(StrategyFailure)`,
    one collection error and seven dependent call failures. This run
    predates the single-pass bar validation change in Mario.
    Same directory: `trade-clock-4a2f429b4-z7Hw.log`.
    On optimized candidate tree `336cd9e6c434`, the unchanged Mario
    snapshot `3fae01db269b` passed `make session-trade-fitness-test`
    in 484.89 s at 3,040,664 KiB peak RSS. The drawdown test ran and
    covered 6/6 declarations. This used a separately pinned VM and
    worker. Repeat with the release toolchain and the full grid before
    closing this gate. See `trade-fitness` in the December 15 archive.
    Historical diagnostic only (HEAD advanced during compilation):
    `bash build/spy-latest.sh make spy-session-cost-build` on `0b617757c`
    / `166cde6` failed after 6:25.31, peak 4,188,848 KiB, before replay.
    In addition to the residual `Named(StrategyFailure)` collection mismatch,
    `MemberReplayCost.sample_members_1/3` reported `native_ir.cast_check`
    on `$native_call_result`: different ManagedRef semantic identities for
    a result with success payload `MemberCostSample[List[TrendReversionState]]`.
    Nine downstream `native_ir.call_then` errors. Recheck on current HEAD;
    same directory: `grid-clean-0b617757c-Htg4.log`.
    The full `bash build/spy-latest.sh make spy-selection-build` on
    `0b617757c` / `166cde6` passed source checks, then failed after
    11:39.36 at 4,952,992 KiB peak RSS. Six nested collection errors:
    two `Some(decision)` versus `AtomLiteral(none)` and four residual
    `Named(StrategyFailure)` payload mismatches. Sixty downstream
    `native_ir.call_then` messages are not sixty distinct failures.
    No replay started. See `reconcile-0b617757c-0UUJ.log` in the same
    directory. The snapshot predates the separate case-scrutinee finding.
    `make session-swarm-runner-test` on the same compiler also fails
    before executing parity assertions (7:47.72, 3,546,236 KiB peak RSS).
    Four nested collection errors and 28 follow-on continuation errors;
    see `cohort-native-0b617757c-7GJz.log`. This gate does not use the
    rolling controller or its training audit.
    With the shared six-rule cohort, the same `1638bef06` release passes
    the native `make spy-style-matrix-test` (real six-rule construction)
    and source checks. `make session-swarm-runner-test` stops before
    independent/shared checkpoint assertions (two `Some(decision)`
    inference failures plus two unresolved `Named(StrategyFailure)` layouts).
    The CLI build hits the same two causes, two and four sites respectively,
    after 9:44.20 at 4,840,476 KiB peak RSS. No additional root diagnostic.
    Logs: `cohort-matrix-1638bef06-IMtF.log`, `cohort-1638bef06-n5yj.log`,
    `cohort-build-1638bef06-U53y.log`. Use the same latest wrapper above.
    Retried on committed `c05d79b2e` with Polars `166cde6`: both source
    checks passed, but `bash build/spy-latest.sh make session-swarm-runner-test`
    failed before the first test in 11:44.42 at 4,021,164 KiB peak RSS.
    The generic-call atom change does not resolve the two
    `Some(decision)` versus `AtomLiteral(none)` errors or the two
    `Named(StrategyFailure)` mismatches. All four are nested under
    `native_ir.call_profile_missing`. Log: `shared-release-c05d79b2e-nVJV.log`.
  - [ ] **Multi-root test interface discovery vs PyTorch fixture layout.**
    On Terlan `b981bd37b`, PyTorch `ddcfb8c`, ndarray `da714c6` both
    helpers build. From terlan-pytorch, run
    `terlc test tests/pytorch/PpoSamplingTest.terl tests/pytorch/PpoMinibatchTest.terl`.
    Before tests run, discovery objects to the unrelated
    `tests/cxx/AggregationNativeBehaviorSupport.terl` declaring
    `pytorch.AggregationNativeBehaviorSupport` rather than
    `cxx.AggregationNativeBehaviorSupport` (`torch-native-b981bd37b-aTUE.log`).
    Running each absolute path separately as in the package Makefile passes
    3 sampling/gradient tests and 1 actor/critic optimizer test
    (`torch-sampling-b981bd37b-h7fV.log`, `torch-gradient-b981bd37b-wNj6.log`).
    Establish whether the package's test paths must be migrated or the
    multi-root interface closure should exclude unrelated support modules.
  - [x] **Six-rule checkpoint assertions on the combined candidate.**
    On optimized tree `7eb7b7db9dc2`, the original project inventory
    (`27f0aa524d44`) passed `make session-swarm-runner-test` unchanged.
    All four tests ran with 32/32 declarations covered in 731.79 s
    at 3,589,012 KiB peak RSS. Checks include resumed versus full
    execution, shared versus independent accounts and reverse order.
    See `_validation/specialization-ownership-2026-12-15/integrated/cohort`
    in the parent workspace. Confirm the release revision separately.
  - [x] **Six-rule CLI compilation on the combined candidate.**
    On the same optimized tree, the original trading-session-selection-runner
    inventory (`bca6b1c894f7`) passed source checking in 124.60 s and the
    incremental VM release build in 1,331.30 s at 4,434,508 KiB peak RSS.
    The runner occupies 37,958,992 bytes (SHA-256 prefix `2aa4cb9b738f`).
    The cohort evidence directory contains both logs and the runner digest.
    Check wrapper admission and packaged execution separately.
  - [x] **Original CLI and process controls on the combined candidate.**
    Optimized tree `7eb7b7db9dc2` passed `make spy-selection-build`
    in 365.91 s at 4,792,916 KiB peak RSS. The unchanged application
    produced a 35,871,069-byte runner (SHA-256 prefix `1852c86aa092`).
    The packaged runner passed `make spy-control-process-test` for invalid
    mode, missing calendar and both source-identity mismatches. See
    `_validation/specialization-ownership-2026-12-15/integrated` in the
    parent workspace for the source patch, build timings and manifest.
    Selection and control execution require separate verification.
  From Mario, exact inputs and diagnostic:

  ```sh
  w="$PWD/target/goal-continuation-2026-12-14/spy-QtYF7l"
  d="$w/current-72cd"
  cat "$w/joint/release-paired-ogW9.log"
  cd "$d/current"
  ulimit -s 131072
  export TERLAN_BUILD_JOBS=5 TERLAN_REPOSITORY_ROOT="$d/terlan/terlan"
  export TERLAN_STDLIB_ROOT="$TERLAN_REPOSITORY_ROOT/std"
  tools="$d/release/target/release"
  export TERLAN_VM_RUNNER="$tools/terlan-vm" TERLAN_NATIVE_WORKER="$tools/terlan-native-worker"
  "$tools/terlc" build --incremental applications/trading-session-selection-runner --target terlan-vm --release
  ```

- [ ] **2026-12-15 — surface dependency trait arity diagnostics at the
  consuming check.** With compiler `d1db963381d3` the client of a four-package
  probe reports only `no receiver method evaluate / 1 for engine.Task[provider.Simple];
  candidates: engine.Task[T0]`. Checking the provider directly reports
  `Backend expects 3 type argument(s), found 2`. This is a diagnostic gap,
  **not** evidence of invalid receiver resolution: a stage prepared for
  the inferred-receiver branch was checked against the explicit-receiver
  build. Importing the trait in the client did not help. With explicit
  receiver arguments the provider, engine and client all passed separately.
  Reproduce with `terlc check src` inside `client/`, then `provider/`,
  under Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/current-72cd/provider-probe/`.
  The passing counterpart is in `full/`. Preserve the upstream arity
  reason or name the invalid provider instead of only reporting the
  downstream missing receiver.
  **December 15 retest.** The receiver-aware compiler `8fd2ea413e3e`
  accepts the original source. Supplying only one independent argument
  (`Backend[Int]`) reproduces the missing diagnostic. The reverse
  mismatch also matters. The full form with a repeated owner fails in
  both provider and engine, but both cold and warm client checks succeed.
  Check the raw declarations before normalization. See workspace evidence
  `_validation/specialization-ownership-2026-12-15/imported-traits`.
  **Candidate validation.** Tree `ab7abe165662` passed 1,216 focused tests
  and the separately run standard library contract. All 19 CLI checks
  in `imported-traits/selected` returned the expected status. File,
  directory and project checks locate the malformed provider. A direct
  check emits one diagnostic with the source argument count. Warm checks
  catch repeated owners and recognize repairs. An unrelated malformed
  module does not block the client. Full admission remains open.

- [x] **2026-12-15 — document the packaged application exit protocol
  for CLI authors.** This is a discoverability finding, **not** a VM
  miscompilation. Mario's three runners assumed a bare Int returned by
  `main` became the OS exit code. With compiler `b48b0b52eb615e0f` and
  VM `c558602a4b6a`, invalid configuration (2), missing calendar (3),
  changed calendar (3) and changed prices (3) all exited 0. This matches
  `RunResultMode::Application` in `crates/terlan/src/vm/main/native_image_runner.rs`.
  A release executable returning the tagged tuple `{ExitStatusTag, 3}`
  with `pub type ExitStatusTag = Atom["exit_status"].` exited 3. Please
  document this alongside executable entry points, including the 0..255
  range and distinction from ordinary application return values. Mario
  has added an explicit result type and a packaged-process regression.
  Evidence under Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/`:
  `control-denial-niYM/`, `exit-probe-qOaq/`.

  The startup section of `docs/runtime/SINGLE_EXECUTABLE_SPEC.md` in
  candidate tree `d38fd91aa4d9` documents the protocol. Seven standalone
  release executables confirmed it with an empty search path. A bare 3
  and an unrelated tagged pair exited 0. The `exit_status` pairs returned
  0, 3 and 255 exactly. Codes −1 and 256 produced a range error and
  exited 1. All seven left stdout empty. See `integrated/unified/exit-status`
  for the candidate document, source, tool hashes and results. The change
  is queued for integration.

- [ ] **2026-12-15 — profile source-check latency for concrete replay account
  admission.** With the same receiver migration and compiler SHA-256 prefix
  `b48b0b52eb615e0f`, running `terlc check src` from
  `applications/trading-session-selection-runner` passed in 67.50 s
  (56.61 user s, 356,828 KiB peak RSS) before adding trial checks and
  151.09 s (143.37 user s, 356,500 KiB) after. The latter adds two
  concrete receivers that compare nested replay states, call
  `finish(...execution_state())` and check the resulting reports, and
  retains the full reference plan. No market data was read. These were
  separate stages under concurrent load, not an isolated regression
  measurement. Profile type resolution and structural equality on the
  two workload snapshots before attributing the cost. In Mario under
  `target/goal-continuation-2026-12-14/spy-QtYF7l/`, compare
  `dd9-current/spycontrolcheck` and `dd9-current/control-admission`;
  timings: `joint/spyreplay-check-Vxoj.log`, `joint/spyreplay-check-W6jB.log`.
  A related focused native test in `dd9-current/spycontrol` took **11m56.98s**
  (1,966.15 user s, 129.13 system s, 1,319,332 KiB peak RSS) with six build
  jobs. Both plan-construction tests passed, covering one declaration.
  This test imports the complete application dependency graph but does
  not load CSV data or execute a historical replay. From the same package:
  `terlc test tests/trading_session_selection_runner/SpyControlPlanTest.terl --coverage-source src/trading_session_selection_runner/SpyControlPlan.terl --coverage-threshold 100`.
  See `joint/spycontrol-mNja.log`. Account for concurrent jobs and
  distinguish compilation from test execution when profiling.

  **December 15 source check.** With compiler tree `d38fd91aa4d9`,
  Polars `166cde6` and fresh compiler caches, the before/after/after/before
  sequence took 36.92, 23.42, 21.86 and 23.67 seconds. The two application
  snapshots differed in `SpyControlPlan` and `SpyControlReplay` only.
  Type checking the latter took 385, 442, 432 and 389 ms. With all three
  structural equalities intact it took 437 and 440 ms in a separate
  comparison. Replacing just those comparisons with `true` in a disposable
  copy took 435 and 486 ms. This check ran no strategy or historical data.
  These measurements under concurrent load do not reproduce an 83-second
  increase attributable to those comparisons.

  A second check of unchanged inputs missed all 1,956 dependency syntax
  entries, then reused 2,075 interfaces. On an independent copy, a SQLite
  trace counted 1,891 keys evicted and reinserted in the same check.
  Compare the first and subsequent unchanged checks separately and retain
  layout, source identity and receiver validation on cache hits. Inputs
  and logs are in `integrated/replay-latency` and `integrated/cache-aggregate`.

  Four paired checks of the same Mario sources compared compiler trees
  `00d8922d80eb` and `f55cf49e3fa5` on alternating cores. Deferring syntax
  cache writes in bounded batches preserved 1,881 of 1,956 entries on the
  first unchanged scan, up from zero in every pair. Mean elapsed time fell
  from 25.96 s to 9.57 s. Cold checks averaged 40.45 s and 37.56 s. On the
  next unchanged scan both reused 1,955 entries and averaged 7.90 s and
  8.69 s respectively. Both reused 2,075 interfaces on each unchanged
  scan. The candidate rejected malformed and relocated dependencies and
  accepted the restored source. All 20 cache tests passed. See
  `integrated/scan-cache/paired/trials.csv` for individual measurements.
  Repeat against the release candidate before claiming a general speedup.

- [ ] **2026-12-15 — finite rolling-controller replay exceeds the native
  specialization budget.** After the panel fix, integrated compiler SHA-256
  prefix `b48b0b52eb615e0f` passed the one-switch regression (2 tests,
  70/70 declarations). The two-switch fixture passes source checking in
  11.06s but fails before test execution in 6m02.19s (2,935,556 KiB peak):
  `native_ir.generic_budget` for `validation_selection.IdentifiedSelectionTest`,
  0 earlier bodies, 128 distinct keys across 105 templates, largest count
  **two**. The rejected request is the first for
  `BoundarySessionBacktestRunner.complete_prepared_session`, reached via
  `development_search -> walk_with_draw -> advance_recalibrated -> execute_step
  -> execute_next_session -> complete_session -> prepare_and_complete_session`.
  Check legitimate finite breadth vs duplicate nominal/expanded signatures.
  Keep safeguards against pathological specialization; require the unchanged
  full test, not a split or an increased limit in Mario.

  **December 15 independent reproduction.** Release-profile tree
  `642e01dcb771` passed the same source check in 4.38 s. The unchanged
  progress and coverage command failed in 152.06 s at 2,732,160 KiB RSS.
  It reported the same 128 keys, 105 templates and first rejected request.
  A flat Int-only control with 128 distinct generic identity functions
  passed. Adding a 129th failed with one key per template, both within
  one provider and across three. Duplicate keys cannot explain the flat
  control. Check the real replay separately before accepting a change
  to how the budget is charged. Sources, hashes and commands are in the
  parent workspace under `_validation/specialization-breadth-2026-12-15`.

  **December 15 isolated trial.** Tree `8b5f658e0d75` charged each
  provider independently within the consumer, preserving the 128-body
  guard per provider, a 128-step worklist chain bound and the shared
  4,096 application ceiling. The 129-call control passed across three
  providers and still failed within one. The unchanged rolling test
  requested 146 bodies from 25 providers, at most 17 from any provider.
  Both tests passed with 87/87 declarations covered. Wall time was
  477.34 s, including 304.557 s for the native image and 8.021 s for
  execution. Peak RSS was 4,594,424 KiB. See `candidate/after.log` and
  `candidate/after.time` in the same evidence directory.

  The separate `dd9-current/control-exit` CLI built in 510.72 s and
  rejected an invalid mode with status 2. Its SpyControlReplay module
  matched the original reproduction, but other sources differed and the
  trace did not show any module reaching 128 bodies. Keep this open
  pending compiler integration and comparison on the original source.
  Neither check executed the full historical replay.

  From Mario, set `w=target/goal-continuation-2026-12-14/spy-QtYF7l`.
  Logs: `$w/joint/{rolling-exact-AsLV,rolling-test-Y2ED,explore-test-lV3l}.log`.
  In `$w/dd9-current/rolling/validation/identified-session-selection`
  (isolated receiver migration), with matching compiler, std, VM, worker
  and Polars helper exported and a 128 MiB stack:

  ```sh
  export TERLAN_BUILD_JOBS=6
  f=tests/validation_selection/IdentifiedSelectionTest.terl
  "$TERLC" check "$f"
  bash ../../tests/selection-progress.sh "$TERLC" test "$f" \
    --coverage-source ../../packages/trading-backtest-application/src/trading/backtest/application/selection \
    --coverage-source ../../packages/trading-backtest/src/trading/backtest/adaptive/SessionSwarmReplayFailure.terl \
    --coverage-threshold 100
  ```

- [x] **2026-12-15 — native constructor specialization, list of imported
  two-parameter studies.** Compiler SHA-256 prefix `dd9ea05f9660fbd6`,
  receiver-migrated Mario stage. Run `make identified-session-selection-test`
  with that development toolchain. In `IdentifiedSelectionTest.repeated_study`,
  `first` is a parameter of type `BalancedSelectionStudy[TrendReversionPopulation,
  TrendReversionState]`; `Some(second) <- BalancedSelectionStudy(holdout, up, down)`
  follows two successful generic `evaluate_path` calls. Then
  `Some(panel) <- BalancedSelectionPanel([first, second])` fails before execution:
  `native_ir.generic_argument`, cannot infer argument 1 for
  `$constructor_call_BalancedSelectionPanel_1/1` from `List(Var(first),Var(second))`
  against `List(Apply(...BalancedSelectionStudy;Named(P),Named(S)))`.
  Evidence under `mario/target/goal-continuation-2026-12-14/spy-QtYF7l/`:
  `joint/panel-test-XsmY.log` (4m53s), source in `dd9-current/marks/`.
  Controls `list-panel-test`, `list-panel-imports`, `list-panel-nested`
  pass `terlc test src/probe/ListPanelTest.terl`; a generic list alone
  does not reproduce this. Require both concrete arguments preserved through
  the full native fixture and reject differing state types. This blocks the
  multi-pair evaluation test, not previously compiled SPY runners.
  Confirmed on the staged fixture including the episode reward and
  policy-change test: `terlc check tests/validation_selection/IdentifiedSelectionTest.terl`
  passes in 30.62s (`joint/episode-check-z7Lo.log`), while native test
  lowering fails at the identical list expression after 5m24.73s
  (`joint/episode-test-OTE0.log`). Run the check from
  `dd9-current/marks/validation/identified-session-selection`.
  **December 15 integrated replay.** On the migrated fixture, the compiler
  recovered the same population argument twice. It represented the state as
  a qualified reference on one path and an expanded record on the other.
  That created a union of two study types. Tree
  `0df065d4b5df02cd23546d6758397d517820d2d7` preserved both arguments and
  passed both tests, 61/61 declarations and all five ordered progress marks.
  A same-layout record with a different name still failed at the panel call.
  The 898.80 s measurement includes compilation and coverage of the selection
  fixture. It does not measure a full SPY replay. Local inputs and logs are in
  `../_validation/selection-panel-2026-12-15`.
  The independent Mario run passed both tests with 70/70 declarations
  covered and the same five progress marks. The isolated panel change
  reached main in `976e98ed5` after 1,001 native and VM tests passed.
  - [ ] Repeat this fixture on the release toolchain with the matching Polars
    helper. The integrated compiler includes additional unpublished work.

- [ ] 2026-12-15: join both success variants of a locally inferred
  `Result[Option[Int], Int]` in native IR. From Mario set
  `w=target/goal-continuation-2026-12-14/spy-QtYF7l` and
  `cd "$w/optional-ballot"`. Standalone `terlc check choice_test.terl`
  succeeds but `terlc test choice_test.terl` fails before execution:
  `native_ir.collection_value: cannot infer Tuple([Atom("some"), Var("value")]) as AtomLiteral(none)`
  in `choice_test.choose/1`. Reproduced on binaries with SHA-256 prefixes
  `fae0393fdd06b768` and `ab720f2eef998e8f`; logs and hashes beside fixture.
  A local `let choice = case items` returns `Ok(None)` for empty and
  a nested case forwarding `Err(reason)` or `Ok(Some(value))` otherwise.
  Regress empty, positive, negative and permuted branches; require
  `Ok(0)`, `Ok(2)`, `Err(-1)` respectively without narrowing to the first arm.
  Real caller: Mario `make session-swarm-test` fails with the same cause
  inside `native_ir.call_profile_missing` for `SessionBallot.$constructor_SessionBallot_0/5`
  (`$w/joint/ballot-GV6r.log`, source snapshot in `$w/session-ballot`).
  This blocks unequal warm-up in the selector, not the earlier running replays.
  Retest on development compiler SHA-256 prefix `3227613446ad3075ef`:
  source still passes, native still rejects the Some payload. Independently
  the pre-ballot four-member fixture still fails in `SessionSwarmRunner.start_4/5`
  with the managed-reference `native_ir.cast_check` below (6:42.23,
  4,746,796 KiB peak, `$w/joint/grid-322761.log` and `.sha256`).
  - [x] Candidate `f77c2d575602` joins the two single-payload success
    variants and keeps the Option layout consistent in both list orders.
    All four branch permutations passed as scripts and in a module.
    The typed helper and all 212 focused Rust tests passed. On the
    receiver-migrated Mario snapshot both unchanged SessionSwarm tests
    passed with 6/6 declarations covered (2m 36.79s, 894,144 KiB peak).
    See `../_validation/ballot-order-2026-12-15` for inputs and evidence.
    Repeat with release tools before closing the external finding.
  - [x] Mario independently retested candidate compiler SHA-256 prefix
    `dd9ea05f9660fbd6be` on December 15. The isolated receiver migration
    matched all 2,894 entries in `manifests/adapt.sha256`. The small
    choice probe and `session-swarm-test` passed (2 tests, 6/6 declarations).
    The same toolchain passed the daily four-member runner (3 tests,
    21/21 declarations) and the new mixed-clock runner including
    resumption across unequal readiness (4 tests, 27/27 declarations).
    See Mario `$w/joint/dd9-verified-ballot.log`, `dd9-runner.log` and
    `dd9-mix-BwvM.log`. Not a release-tool or full-history result.
    Package compatibility: `terlc check src` in the selection app passed
    with the older Polars source, but the build rejected its 1,045
    `native` bodies (`dd9-build.log`). Pair the candidate with bodyless
    declarations from Polars `166cde6`; do not interpret a local application
    source check as checking the native dependency implementation.

- [ ] 2026-12-15: distinguish a flat source `when` chain from deliberately
  deeply nested scalar cases. In Mario set
  `w=target/goal-continuation-2026-12-14/spy-QtYF7l`. Repro:
  `cp "$w/case-depth/source-65.txt" /tmp/depth_test.terl`, then
  `terlc check /tmp/depth_test.terl` succeeds but
  `terlc test /tmp/depth_test.terl` rejects
  `error[native_ir.case_depth_limit]: scalar case nesting exceeds 64 expressions`.
  The fixture has a single `when` with successive
  `Some(xN) <- step(xNminus1)` and one fallback. 64 passes both;
  65 fails native only, on both the joint compiler and development
  SHA-256 prefix `1e3731c2504a7a8b`. See `$w/case-depth/new-*.log`.
  Mario's full source repro is `$w/case-depth/IdentifiedSelectionTest.terl.txt`
  (67 binds across two sequential blocks; 63 previously passed).
  `$w/joint/idle-identified.log` reports 2:04.69, 3,707,940 KiB peak.
  Preserve the stack protection in native_ir/case_lowering/limits.rs;
  investigate iterative lowering of sequential binds or an earlier
  source-located diagnostic if this is an intentional language limit.
  Check first-failure short circuit and identical successful payloads.
  Reproduced on the receiver and List candidate `c89345ffd` on 15 December.
  The provided Option fixture passed checking at 64, 65 and 67 steps.
  Native execution passed at 64 and rejected 65 and 67 before running.
  A separate Result fixture checks the final payload and the first,
  middle and last error with no matching branch past the failing step.
  It passed both tests at 4 and 64 bindings and failed admission at 65
  and 67. Core lowering in `typeck/core_expr_lowering/grouped_let.rs`
  folds the bindings into nested success arms before the depth check.
  - [x] Candidate `cc819d3230cc` distinguishes generated constructor
    success arms from explicit nesting. Option and Result chains at 65
    and 67 now execute. The flat limit is 128 while explicit nesting
    remains capped at 64. The next depth fails in both boundary tests.
    Mario's unchanged 67-binding paired replay passed in 13m 40.10s
    (4,141,204 KiB peak RSS) on a migrated snapshot using Polars
    `166cde6`, ndarray `317915a` and PyTorch `ddcfb8c`. Both sources
    were bound and substitution was rejected. See the local bundle
    `../_validation/flat-when-2026-12-15`. Repeat with release tools.
  - [ ] Release parity, December 15: Mario's real 75-binding flat
    `when` in `SessionSwarmTest.profitable_member_can_be_vetoed_then_go_offline_and_recover`
    passes source checking on `1638bef06` but
    `bash build/spy-latest.sh make session-swarm-test` still fails
    `native_ir.case_depth_limit` at 64 before executing either test.
    Recheck the two distinct recovery durations and the unresolved
    tail after integrating the flat-chain fix. Logs under Mario
    `target/goal-continuation-2026-12-14/spy-QtYF7l/joint/`:
    `recovery-check-1638bef06-t1Kk.log`, `recovery-multiple-1638bef06-tKlj.log`.
    **Combined candidate verified on December 15.** Optimized tree
    `7eb7b7db9dc2` passed both tests in `make session-swarm-test` on
    the original Mario snapshot `1185e77ff75a` with 12/12 declarations
    covered. Elapsed time was 160.60 seconds and peak RSS was
    1,100,032 KiB. The unchanged 75-binding test checks one completed
    recovery with two sessions still unresolved, followed by two
    completed recoveries totaling three sessions with a longest duration
    of two. Recheck on the release revision before closing this item.
    See `_validation/specialization-ownership-2026-12-15/integrated/cohort`
    in the parent workspace.
    The same release with Polars `166cde6` also rejected the updated
    walk-forward checkpoint fixture on December 15. The selection CLI
    and `terlc check tests/validation_selection/IdentifiedSelectionTest.terl`
    in `validation/identified-session-selection` passed, but
    `bash build/spy-latest.sh make identified-session-selection-test`
    stopped at `native_ir.case_depth_limit` (64) before test execution.
    Recheck greedy and exploratory estimator retention after integration.
    Same log directory: `bank-cli-1638bef06-d22J.log`,
    `bank-fixture-1638bef06-WJYe.log`.
    The subsequent shared-episode parity fixture on the same release also
    passed source checking but failed at this limit before running the
    independent ledger comparisons (8:03.05, 3,255,628 KiB peak RSS;
    `episode-native-1638bef06-CvPA.log`). No depth override used.

- [ ] 2026-12-14 Mario: isolate native `error[if_clause]: no native if
  condition matched` in `four_independent_accounts_rank_within_style_and_resume_without_resizing`
  under `make session-swarm-runner-test` from Mario. The two-model
  control in the same executable passed. Four-model specialization uses
  `SessionPopulation[TrendReversionGrid, List[TrendReversionState], TrendReversionFailure]`
  with start_batch, advance and whole-checkpoint equality. The standalone
  style ranking gate passed 12 tests, 47/47 declarations. Reproduce via
  `source target/goal-continuation-2026-12-14/spy-QtYF7l/joint-env` then
  `ulimit -s 131072; make session-swarm-runner-test`. Evidence:
  `$w/joint/style-grid.log` (3:45.72, 4,700,584 KiB peak RSS). This
  is a runtime symptom on the pinned development toolchain, not yet
  attributed to a specific compiler pass or confirmed against HEAD.
  Compare direct model stepping with the generic allocator; preserve
  source location for native unmatched conditions to distinguish an
  application error from a representation/dispatch failure.
  Isolation: the grid-only test runs all four accounts through four
  closes and checks valuation order successfully; two-model replay
  still passes (`$w/joint/style-isolation.log`). In ten prefix probes
  the mandate alone passes but even `driver.start(membership, scoring,
  mode, first)` matched on Ok/Err fails before any resume or equality
  test. Additive start_batch also fails. See `$w/joint/grid-prefix.terl`
  and `$w/joint/style-prefix.log`.
  Separate development compiler probe, **before runtime**: in
  `$w/style-dev/validation/boundary-session-moving-average` run
  `terlc test tests/validation_boundary_session/SessionSwarmRunnerTest.terl --name four_independent_accounts_rank_within_style_and_resume_without_resizing`.
  With compiler SHA-256 prefix `060f1ffd9dd27dc9` at launch, the root
  diagnostic under `native_ir.call_profile_missing` was
  `native_ir.cast_check` in `SessionSwarmRunner.start_4/5`: lowering
  `Err({SwarmFrameRejected, reason})` changes ManagedRef representation
  (semantic IDs starting `202,246,18,14` and `46,151,250,60`).
  The `start_batch_1/5` and test `call_then` errors follow it.
  Complete type and cast tree: `$w/joint/grid-dev.log`; 6:14.92.
  Shared validation binaries changed on disk during compilation; do
  not infer a particular commit or that both symptoms have one cause.
  Narrowed pinned runtime repro in `$w/style-prefix/validation/boundary-session-moving-average/tests/validation_boundary_session/SessionSwarmRunnerTest.terl`:
  `probe_selector`, `probe_accounts`, `probe_manual`,
  `probe_manual_projection` and `probe_plain` pass. The direct
  `SessionSwarmReplay(..., initial, ..., grid.member_valuations(initial), None)`
  and projection of `replay.members` succeed. `probe_one` fails even
  with just one row (same two members as plain, but List-valued state)
  via generic `driver.start`. `probe_legacy` also fails for the grid
  with original MAXIMIZING. No multi-session processing, style
  allocation or four-member interaction required. See
  `$w/joint/style-stage.log` (5 passed, 2 failed).
  2026-12-15 repeat: pinned compiler `9646c36415032405`, VM
  `442b819c216d69f7`, worker `2e6db43f94626aa7` (SHA-256 prefixes,
  all three hashes rechecked after the run). The entire first diagnostic
  in `$w/joint/grid-latest.log` is byte-identical to that in
  `grid-dev.log`, including both semantic IDs and the cast tree.
  Elapsed 6:24.49; 4,387,884 KiB peak. This confirms the lowering
  failure independent of concurrent replacement of the original files.
  On 15 December, a reduced example with an explicit standard List
  import reproduced the runtime failure even with no source-level
  conditional. Calling the ranking receiver with a literal result
  reproduced the representation cast failure. Both controls passed after
  normalizing the two qualified spellings of the standard List. Keep
  the full four-account test and the release-tool replay as separate gates.

  - [x] Replay the four-account test on the isolated receiver migration.
    With the same test file, inputs and fresh caches, tree `06696d678`
    failed with `if_clause` after 9m 52.45s. Candidate `c89345ffd` passed
    in 9m 09.85s at 3,498,724 KiB peak RSS. The candidate also passed
    17 reduced checks. Retain the release-tool and full-history gates.
    The source snapshot, input manifests, commands and timings are under
    `_validation/list-state-2026-12-15` in the parent workspace.
  The 00:03 development build (compiler `1e3731c2504a7a8b`) reproduced
  the same byte-identical diagnostic on the frozen fixture in 5:37.50,
  peak 4,779,204 KiB. See `$w/joint/grid-0003.log` and
  `$w/joint/grid-0003.sha256`; compiler, VM and worker hashes verified
  again after completion.

- [ ] Retire stale test interfaces after a source is renamed or removed.
  In a fresh library with an empty `src`, run `terlc test tests/probe/firstTest.terl`
  on a module `probe.firstTest` declaring `pub type MyPrivateProbeMarker.`
  and one passing test. Move the file outside the source tree. Change the
  module name to `probe.secondTest` and run the renamed file in the same
  project. Both files pass with independent caches. Reusing the default
  cache or an explicit `--cache-dir` rejects the second file with
  `duplicate_atom_alias` against the deleted module. Tree `c89345ff`
  retained the first interface in `interfaces.typi` without a directory
  owner. Verify renames, deleted sources and two projects sharing a cache.
  Preserve rejection of simultaneous declarations and transitive conflicts.
  - [x] Focused VM candidate `93018fcf4393` scopes cached interfaces to
    the project and ordered source roots. After a complete inventory,
    retire absent names and require a matching checked manifest before
    reusing the entry. Removing only the interface was insufficient.
    Restoring identical source bytes could bypass a live alias conflict.
    All 14 CLI checks passed in both normal and low-memory modes,
    including removal, restoration and two projects sharing a cache.
    All 41 storage and 159 selected compiler tests passed, including
    duplicate aliases through transitive imports. The CLI tree
    `f5593c82f2ef` differs only in two test fixtures. Local reproduction
    and checksums are in `../_validation/test-rename-2026-12-15`.
    Verify again with the release tools.

- [ ] Check structural evidence through a public nested field across
  packages. On 2026-12-15 Mario's local debug `terlc` (SHA-256 prefix
  `a7825e18d8aa`) needed an extra type import at the call site.
  From Mario's `packages/trading-statistics`, remove just
  `import trading.pricing.option.continuous.Claims.{Mark}.` in a copy
  of `tests/trading/literature/hull/chapter15/EuropeanTest.terl` and
  run `../../../terlan/terlan/target/debug/terlc test` on that suite.
  `hedge(42.0, m, r, c.mark)` reported `unproven_implication` with
  “no visible struct shape” for the public `Claims.Mark` returned in
  `European.Call`, then a field error on T16. Adding the import alone
  passed all five tests. Check whether the shape can follow the field
  type without exposing private fields. If a named import is required
  by design, suggest it in the diagnostic. Preserve rejection of
  missing fields. See Mario's `target/hull-euro15.log` and
  `target/hull-euro15retry.log`. Recheck with the release tools.
  The same diagnostic occurs with a direct return value on local
  0.0.11 `e57bd305c768` (2026-12-15). In Mario's
  `packages/trading-statistics/src/trading/statistics/exotic/CompoundHedge.terl`
  remove only `Partials` from the selected `Compound` imports. From the
  statistics package run `terlc check src/trading/statistics/exotic/CompoundHedge.terl`.
  The value extracted by `Some(x) <- call_partials(...)` cannot supply
  `match_spot(x, y)` with its public dx and dxx fields. Restoring the
  type import passes. See `target/hull-partials-no-import.log`. Preserve
  the two real rejections of missing and differently scaled fields in
  Mario's `validate-hedge-units` target.
  Another reproduction on `e57bd305c768` uses an ordered list field.
  In Mario's `packages/trading-core`, omit only `Exposure` from the
  selected `Ito` imports in a copy of
  `tests/trading/literature/hull/chapter28/RiskPriceTest.terl`.
  Running `terlc test` on that file rejects `excess(a,[oil,gold,index])`
  after `Some(a) <- multivariate(...)` with “no visible struct shape”.
  The local company record supplies the same field without difficulty.
  Restoring the type import passes seven tests. Preserve rejection of
  an aggregate variance without signed loadings in `validate-risk-price-types`.
  A transitive result illustrates the same issue in Chapter 30. With
  the same build in Mario's `packages/trading-core`, remove just
  `import trading.pricing.process.continuous.Ito.{Exposure}.` from
  `src/trading/pricing/adjustment/Transfer.terl`. Checking the importer
  `terlc check src/trading/pricing/adjustment/Timing.terl` succeeds,
  then `terlc test tests/trading/literature/hull/chapter30/TimingTest.terl`
  rejects `excess(x,[price])` after `Some(x) <- law(...)` for missing
  shape evidence. Restoring the named import passes the four tests.
  Compare `target/hull-timing30.log` and `target/hull-timing30b.log`.

- [ ] Make lint text slicing safe at UTF-8 boundaries even with a rule
  filter. On 2026-12-15 local 0.0.11 `e57bd305c768` panics at
  `crates/terlan/src/commands/lint/rules/maintainability.rs:106:37`
  while running `terlc lint --only TL0006`. In a copy of Mario's
  `packages/trading-statistics/src/trading/statistics/distribution/GammaLaw.terl`
  replace the comment line above `shift` with
  ` * expansion through 1/x^11. Here log Γ(x+1) = log x + log Γ(x).`
  and lint the file. Byte 39 falls inside Γ (38..40). Spelling
  Gamma in ASCII works. Add a regression for multibyte code points
  in comments and ensure disabled rules cannot panic.

- [ ] Lower a structured case feeding a fallible pattern inside a field
  implication. On 2026-12-15 Mario's adjacent debug compiler (SHA-256
  prefix `a7825e18d8aa`) accepted the shape but failed native lowering of
  `Delivery.exchange[Flow => {...}]`. The binding
  `Ok(package) <- case written { None -> ExpirationStrategy([insurance]); Some(k) -> when {...} else { _ -> None }; ExpirationStrategy([insurance,sold]) }`
  reports `native_ir.suspending_case_scrutinee`, then
  `native_ir.call_profile_missing` for the caller chain. See Mario
  `target/Delivery17-before.terl` and `target/hull-exchange17.log`.
  From `packages/trading-core` reproduce with
  `../../../terlan/terlan/target/debug/terlc test tests/trading/literature/hull/chapter17/ExchangeTest.terl`
  using that source for `src/trading/hedging/options/Delivery.terl`.
  Check the nested failure path for compatibility of Option and Result
  during type checking as well. A separate helper can normalize both
  alternatives to Option before destructuring.

  **Hull 21 reproducer, December 15.** Local debug `a7825e18d8aa`
  also fails with Option on both branches. In a copy of Mario's
  `packages/trading-statistics/src/trading/statistics/numerical/Reprice.terl`,
  move the income repricing into the last binding of `estimate` before
  the outer `else`, using the following form.

  ```terlan
  Some(phi) <- if {
      future -> Some(0.0);
      _ -> when {
          Some(tq) <- crr(dt, r, income, v);
          Some(other) <- price(tq, grid, right, s, k)
      } else { _ -> None };
      Some((other.price - m.value) / h)
  }
  ```

  Return `Greeks(m, vega, rho, phi)` after the two difference
  calculations. From `packages/trading-statistics`, run
  `../../../terlan/terlan/target/debug/terlc test tests/trading/literature/hull/chapter21/RepriceTest.terl`.
  The recursive tree price call in one branch triggers
  `native_ir.suspending_case_scrutinee` and then
  `native_ir.call_profile_missing`. See Mario's
  `target/hull-reprice21-native-ir.log`. Check the unshifted futures,
  shifted spot and failed repricing paths. The workaround branches
  after the outer match and constructs the result on each branch.

  **Hull 23 reproducer, December 15.** Local debug `a7825e18d8aa`
  accepts the following body for `evaluate` in Mario's
  `packages/trading-statistics/src/trading/statistics/conditional/Calibration.terl`
  under `terlc check`. Both alternatives use Option and no field
  implication is involved.

  ```terlan
  when {
      Some(loss) <- case width {
          Some(n) -> squared_error(m, xs, n);
          None -> when { Some(s) <- conditional(m, xs) } else { _ -> None };
                  Some(-s.total)
      }
  } else { _ -> None };
  Some(Estimate {model: m, loss: loss}).
  ```

  From `packages/trading-statistics`, run
  `../../../terlan/terlan/target/debug/terlc test tests/trading/literature/hull/chapter23/CalibrationTest.terl`.
  Native lowering reports `native_ir.suspending_case_scrutinee`
  and `native_ir.call_profile_missing`. See Mario's
  `target/hull-calibration23.log`. Put the case at the top level
  and destructure inside each arm to exercise both objectives.

- [x] Investigate script dependency isolation and method diagnostics.
  On 2026-12-14 Mario's local debug `terlc run scripts/NikeCashFlow.terls`
  from `packages/trading-core` reported an unknown `information_levels`
  field in unrelated `trading.market.model.SelfFinancingStrategyEvidence`
  at the declaration of `derive_evidence`. The body calls the generic
  filtration method on line 67. Check whether the method needs an explicit
  import and distinguish a missing method from a missing field. A script
  importing only `Currency`, `ReportingScale`, `StatementAmount`,
  `operating_flow` and `operating_amount` for a one-element USD flow
  should have the same dependency scope as the passing Chapter 14 tests,
  or document the whole-project check. Local reproducer and diagnostic
  retained in Mario's `target/ch14-script-probe.terls` and `target/ch14-probe.log`.
  On December 14, compiler tree `ee614f1e41341f96d35a8147f10b29123c7dc0ae`
  passed the script check and five Chapter 14 tests. Execution failed after
  451.24 seconds on the unrelated module. Checking that module alone produced
  the same field diagnostic. Importing the method, its module or the receiver
  type in separate copies fixed the owner check. A smaller script with a
  transitive import succeeded until an unreferenced sibling had a syntax or
  type error. Verify that both sibling errors remain visible in a full build,
  reachable errors still fail the script, and missing methods point to calls.
  - [x] Limit script execution to reachable project modules. On December 15
    tree `1b2b89fe814e4232cd292cad6bbed08635c356e6` passed 160 selected
    compiler tests and 13 CLI checks, including failures in reachable
    imports, whole-project checks and a standard List from a trait method.
    On a receiver-migrated trading-core copy the original script checked in
    3.18 s and ran in 5.18 s. All five Chapter 14 tests passed. The owner
    still failed at line 61. See `../_validation/selected-scripts-2026-12-15`.
  - [x] Report missing methods at the call. On tree `701e14bd6f9b`, Mario's
    owner check named the qualified `FiniteFiltration` and highlighted the
    invocation at `67:13`. Importing the method, module or receiver separately
    succeeded. The minimal transitive example also succeeds without those
    imports, so requiring a direct import in every case would be incorrect.
    The original script ran and five Chapter 14 tests passed. All 262 selected
    compiler tests, 10 member checks and 13 script/List checks passed.
    See `../_validation/method-and-lexer-2026-12-15` for the source and replay.
  - Mario reproduction on December 15 with the installed debug binary
    (SHA-256 prefix `a7825e18d8aa`). From Mario's root run
    `../terlan/terlan/target/debug/terlc run target/HullScriptProbe.terls`.
    The only Mario import is `trading.pricing.process.continuous.Motion.{shock, standard}`.
    Printing the standardized value of `shock(1.25)` reached the unrelated
    `SelfFinancingStrategyEvidence.terl:61` diagnostic after about seven
    minutes. See `target/hull-probe.log`. The Chapter 14 tests that call
    Motion directly and the standalone `scripts/HullPaths.terls` both
    run. Include this root-package case in release verification. The
    installed binary does not establish a regression in either tree above.

The following Mario findings are release-owned compiler, std/VM, or first-party
package contracts. They were previously preserved in Mario's detailed
toolchain chronology but were not named explicitly in this milestone. Keep each
item open until its domain-neutral regression passes against the exact 0.0.11
candidate; an application workaround is not acceptance.

The [VM collection decision and chapter review](../runtime/TVM_ADAPTIVE_GC.md)
proposes adapting collection to each actor's allocation and survival patterns
while preserving the same ownership rules and safe fallback. The
[SPY profile](../runtime/TVM_ADAPTIVE_GC.md#full-equity-spy-diagnostic)
also points to ordinary VM operations, including field reads. Across
[557 measured collections](evidence/ACTOR_LIFETIMES_2026-12-14.md),
99.50% of prior survivors and 1.33% of new objects survived. Validate
both paths against the unchanged 900-second packaged run.

Separate workload, December 15: Mario's four-model SPY selection runs
on the development VM (`5a1feede1aa1`) were still executing after
3,643 s (style winners) and 3,641 s (equal sleeves), both at 99.4%
CPU. RSS snapshots were 1,047,880 and 1,075,104 KiB respectively with
a 256 MiB managed limit. RSS is **not** the managed charge. These are
concurrent lower bounds on elapsed time, not a heap-limit violation,
hang diagnosis or comparison to the single-model release benchmark.
Measure replay phase, completed sessions, managed charge and native
scratch separately. Mario sample:
`target/goal-continuation-2026-12-14/spy-QtYF7l/joint/four-model-vm-wSLd.log`.
At the December 15 04:24 EET follow-up the same two VM children had
reached 9,439 and 9,437 seconds. Two daily controls from the separate
mixed-clock-capable runner reached 8,398 seconds each. All four used VM
`5a1feede1aa1` at 99.7% CPU, with no output or errors yet. These builds
predate the session observer; this measures elapsed time, not progress
through the data. No jobs were interrupted. Evidence:
`target/goal-continuation-2026-12-14/spy-QtYF7l/joint/four-model-late-M7Dq.log`.

**December 15 component timing, not a strategy replay.** On optimized
`ec8fce558` (compiler `64a533ae31f4`, VM `726c4c6d6538`), Mario's
`make spy-session-cost-build` and `make spy-session-cost` used the full
1,709-session, 664,285-bar input. Identified collection took 417.69 s,
shared daily frame construction 52.58 s. Independent calls to the same
plan validation used by account execution took 44.61 s (6,834 checks)
and 110.85 s (10,251 checks). One ordered sample under concurrent load;
do not attribute the nonlinear difference to any particular VM subsystem.
Elapsed 634.34 s, peak RSS 1,016,020 KiB. On the older VM, the initial
two four-member replays exceeded four hours without reporting a result.
The different binary and workload prevent subtracting the component
numbers from these runs. Evidence under Mario
`target/goal-continuation-2026-12-14/spy-QtYF7l/joint/session-cost-jaq8.log`
with `.out` and `.time` suffixes.

**December 15, 10:09 Riga follow-up (historical VM only).** Both original
four-member processes were still live after 8h21m and the two mixed-capable
daily runs after 8h04m. Each showed about 97% CPU and 1.0-1.2 GiB RSS.
The four attempts still had empty result and stderr streams. Evidence:
Mario `target/goal-continuation-2026-12-14/spy-QtYF7l/`, prefixes
`dd9-{winners,sleeves}.attempts` and `mixed-close-{winners,sleeves}.attempts`.
All used the older `ballot-order/bin/terlan-vm`. These are lower bounds,
not completed timings, proof of nontermination, or measurements of
current HEAD. Compare the instrumented two- and four-member paths on
one verified current runner before attributing this to the runtime.

**December 15 two-member control.** On tree `7eb7b7db9dc2`,
`make spy-member-cost` finished in 2,178.48 s at 1,305,000 KiB peak RSS.
The run covered 1,709 sessions and 664,285 bars. Collection took 456.93 s,
shared frames 66.59 s and member execution 1,649.92 s. Both final equities,
benchmark equity and fill counts (170 and 30) matched the selection-v3
controls. Profile the account execution path next. This run excludes
controller work and does not isolate GC time. See workspace evidence
`_validation/specialization-ownership-2026-12-15/integrated/members`.

**December 15 two-model selection.** On tree `7eb7b7db9dc2`,
`make spy-selection-execute` and `make spy-selection-verify` both passed.
The selection-v3 runner completed 1,709 sessions in 3,763 seconds
with 1,343,664 KiB peak RSS and a 256 MiB managed limit. All five
execution hashes verified, stderr was empty and the report passed
the publication check. The selected account recorded 182 fills and
no rejections. The report SHA-256 begins `3acdc23395f5`. See
`integrated/selection/full-selection/result.txt` in the same workspace
evidence. This runner has a 21,600-second timeout. Keep the 900-second
single-model gate separate.

The isolated `d38fd91aa4d9` selection replay took 4,305 s, used
621,316 KiB peak RSS and reproduced the six-line report byte for byte.
The selection verifier passed. The diagnostic script incorrectly
expected empty stderr. The runner writes progress there by design.
An independent audit matched all 23 lines, including 19 closing times
calculated from the exchange calendar in America/New_York. The
original stop is retained in `integrated/selection/unified-diagnostic`.
The staged inputs still require separate live-revision verification.

**December 15 SPY control.** The same selection runner (`1852c86aa092`)
completed the six decisions and six comparisons in 14,698 s, within the
21,600-second control limit. Peak RSS was 1,854,140 KiB with the 256 MiB
managed limit. The original attempt exited successfully without a
published result directory. The monitor expected empty stderr, but the
runner emitted 14 progress lines. The audit matched those lines exactly,
rechecked the full input and runner manifest and verified all five files
against the original attempt. On a copy, `make spy-control-verify` passed
the decision clock, account, risk and validation suffix checks. See
`integrated/control/diagnostic/result.txt` (SHA-256 prefix `94b6a6c5d1c4`).
Keep publication unverified for this attempt.

**December 15 VM diagnostic.** The two-member profiling run uses
the same release VM (`85bbe6c21d00`). A symbol build matched its
machine code. In the first 10,000 CPU samples, 721 landed in the
layout search inside `project_field`. In samples 32,500–42,499,
1,340 landed there and 1,133 in `descriptor_and_payload`. The later
window includes account and performance state checks. Collection
appeared on 1,581 stacks and validation on 2,740. Stack counts overlap.
These are fixed sampling windows because the launcher can buffer
progress output. Preserve field, descriptor, variant and ownership
checks when measuring lookup changes. See `integrated/profile`.

The completed profile covered 1,709 sessions and 664,285 bars with
170 and 30 fills. Of 156,002 CPU samples, 18,408 landed in the field
layout search and 15,647 in `descriptor_and_payload`. Collection
appeared on 25,029 stacks and validation on 38,506. The nearest
application frame was `InstrumentId.validate` in 5,598 samples.
These counts include runtime calls made from each validator. Use
`complete.py` with `pcs.gz` to reproduce the full counts.

The symbol table contains 12 instances of `descriptor_and_payload`,
each 671 bytes. Five received samples. Of 15,647 samples inside these
functions, 5,643 came from `project_field` and 4,320 from
`ManagedAggregateView::field`. See `integrated/profile/header-pcs.py`.
Measure a shared lookup with the same owner, generation, object-start
and payload checks before drawing conclusions about runtime or size.

In the same profile, 8,485 distinct samples reached three allocation
call sites. The `TVMA` prefix check accounted for 2,719, layout hashing
for 4,046 and key equality for 1,720. Each stack counted once. In an
isolated x86-64 probe the release default `opt-level=1` called a slice
helper for `starts_with`. Level 2 used a length check and a single
four-byte comparison. `first_chunk` produced that comparison at both
levels. The classifiers agreed on all 18,432 inputs per level. See
`integrated/profile/allocation` for the source, assembly and sample audit.
Compare identical VM sources on the same replay and paired probes before
changing the release profile. Include build cost and artifact size.

On tree `0d559141e197`, changing only the Terlan package to optimization
level 2 reduced the release VM from 21,585,808 to 19,791,760 bytes
(8.3%). Cargo reported level 2 on both the library and VM target,
with neither reused. The clean build took 1,504.22 s versus 1,373.70 s
for level 1, and peaked at 5,621,168 versus 5,188,908 KiB RSS.
These were separate builds under concurrent load. See
`integrated/level-two/audit.py` and `integrated/owner-descriptors/build.time`.
Keep the release profile unchanged until execution and pipeline costs
have been checked.

The direct SPY comparison on that tree used the same program and
256 MiB managed heap limit. Level 1 took 1,729.05 s elapsed and
1,617.87 s CPU. Level 2 took 1,480.36 s elapsed and 1,381.09 s CPU
(14.6% less CPU), with peak RSS of 615,456 KiB versus 617,620 KiB.
Both executions matched all 62 reference fields, passed the economics
check and wrote empty stderr. This concurrent pair used the diagnostic
timeout. Neither elapsed time meets the packaged 900-second gate.
See `integrated/level-two/replay/report.json`.

All 132 probe pairs returned the expected checksum. Level 2 used less
CPU time at the paired median in ten of eleven cases. Scalar projection
regressed 11.2% and lost 11 of 12 pairs. The probes shared a core with
another comparison for part of the run. Repeat that case in isolation
before changing release settings. See `integrated/level-two/audit.txt`.

After both comparisons ended, the scalar-only repeat alternated launch
order for 24 pairs on the same core. Level 2 lost 22 CPU and elapsed
pairs. The median paired CPU ratio was 1.2200 and the elapsed ratio
was 1.2155. All checksums matched. Other host work continued during
this repeat. Keep the package-wide level 2 override out of the release.
See `integrated/level-two/scalar/audit.txt`.

The single-model and selection images contained 670 and 1,355 embedded
aggregate allocation descriptors respectively. A directory grouped by
encoded length avoided hashing each complete descriptor. The lookup
still checks the full byte string and uses binary search in groups of
more than eight. At optimization level 1, the median elapsed ratios
against the hash table were 0.1927 and 0.2847. At level 2 they were
0.1839 and 0.2723. The directory won all 12 pairs per case at each
level. A single sorted table lost most pairs on both images.
The probe checked byte mutations, truncated inputs and 512 equal-length
keys. These are static lookup measurements. Verify tree `0f44053d3974`
on the VM suites and paired workloads before judging end-to-end speed.
See `integrated/abi-index`.

All 320 focused VM tests passed on that tree, including duplicate
encodings, truncated keys, different lengths in the same bucket and
fallback buffers whose contents changed. Across 132 alternating release
pairs the median mixed-case CPU ratio was 0.859. Scalar projection
regressed to 1.037 and projection with 128 extra layouts to 1.015.
Reject this candidate before the paired history run. See
`integrated/abi-index/candidate/{test.log,audit.txt}`.

On tree `00eda0978eeb`, one checked lookup handles every pointee
marker. All 318 managed and pure native tests passed, including
interior offsets, foreign actors and two retired heap generations.
The release VM shrank from 21,643,152 to 21,589,904 bytes. All 108
probe pairs returned the expected checksums. Median paired CPU ratios
ranged from 0.943 to 0.998, but the direction varied with launch order
in six of the nine cases. Verify timing on the combined release build.
See `integrated/shared-lookup/checked.txt` and `order.txt`.

**Object start lookup, December 15.** A bitmap reduced lookup time
on dense pages but slowed sparse reads and compaction. A four-header
scan preserved the original 128-byte page index. Checking the first
header separately avoided its sparse-page regression. All versions
checked exact starts against an independent list after 96 histories
of allocation, compaction and rollback, including interior offsets.
The first timing source returned zero for 14 compactions. The repeat
used the Linux thread CPU clock.

Tree `403d9345b0fa` checks the first header, then groups of four and
the final partial group. Repeating the 670 single-model and 1,355
selection layouts in image order gave median paired read CPU ratios
of 0.6084 and 0.6100 in the final probe. Sequential, reverse, repeated
and burst reads all improved at the median. The probe uses actual
field sizes and alignments with synthetic access patterns. Check the
full VM, the scalar projection case and the packaged replay before
promotion. See `integrated/heap-rank/README.md` and `tails/results`.
All 320 focused managed execution and pure native tests passed on this
tree. See `integrated/heap-rank/candidate/test.log`.
The 132 alternating release pairs failed the performance gate.
Scalar projection used 1.005 times baseline CPU at the paired median,
and projection with 128 additional layouts used 1.024 times baseline.
Keep the existing implementation. See `integrated/heap-rank/candidate/audit.txt`.

Classifying each sample once gives 25,029 collection samples, 37,738
field projection samples, 85,480 other managed requests and 7,755
outside those paths. Of the collection samples, 4,642 landed in libc
while shrinking the object table. The return addresses identify 4,536
in the page index and 106 in object headers. Samples measure time spent
in each path. Compare bounded capacity retention across steady
and shrinking heaps before changing collection policy. Reproduce with
`integrated/profile/partition.py`, `shrink.py` and `compact.asm`.

Diagnostic tree `cd7363f94f51` separates the thread CPU time spent in
tracing, survivor measurement, copying, rewriting and compaction. It
records the surviving prefix, live index range, continuation and mailbox
root counts, charges and semispace capacity at successful collections.
The offline reader accepted a synthetic two-collection history and
rejected a skipped sequence number. All 320 managed and native VM tests
passed, including survivor accounting across failed collections.
The historical SPY program `635301de0521` matched all 62 fields and
passed the economics check. One actor completed 557 collections.
Across collections, 99.501% of previously retained objects survived,
compared with 1.328% of newly allocated objects. These are weighted
object counts. Each survivor can contribute to multiple collections.
The 150 collections starting with at least five million objects used
55.08 s of the 78.67 s measured across all five phases.

Tracing used 31.40 s, measurement 4.92 s, copying 13.44 s, rewriting
13.73 s and compaction 15.18 s of thread CPU. Together they accounted
for 6.52% of the run's 1,205.73 CPU seconds. The 99th percentile was
686.64 ms of collector CPU per collection. Measure elapsed pauses and
peer latency separately. This supports testing age-sensitive policies
on large heaps. It also directs the SPY speed investigation toward
ordinary managed operations. The diagnostic took 1,179.68 s elapsed
and cannot certify the packaged deadline. See
`integrated/collector-study/replay/{report,distribution}.json` and
the [adaptive collection validation sequence](../runtime/TVM_ADAPTIVE_GC.md#validation-sequence).

The first page-index experiment kept unused memory after a quiet cycle.
Tree `1de34c2fd4e0` retains one extra growth step only if the previous
cycle needed it. In the steady and doubling probes, 80 cycles caused
zero capacity changes instead of 160, retaining an extra 1 MiB with the
same peak. The quiet, sparse and empty probes retained the original
byte counts. These synthetic probes use an empty descriptor and only
measure table operations. See `integrated/page-retention`.

The direct replay of program `635301de0521` took 1,644.44 s on the
baseline and 1,636.23 s with page retention. Peak RSS went from
1,335,200 to 1,326,548 KiB. Both ran with the 256 MiB managed limit,
matched all 62 fields exactly, wrote empty stderr and passed the
economics check. A 0.5% difference in one concurrent pair does not
justify changing the retention policy. Keep the experiment out of the
candidate. See `integrated/page-retention/replay/report.json`.

The layout index in `integrated/layout-index` passed 318 tests and all
108 paired checksums. Median CPU time fell 14.2% on the 128-layout
probe but rose 39.5% on scalar projection. It lost all 12 scalar pairs
and added 4,096 bytes to the VM. Exclude that experiment from the
candidate. Neither scalar identity collided in the four-slot table.
All five scalar projection sites addressed a singleton bucket. See
`integrated/layout-index/images.jsonl` before attributing the regression
to the collision fallback.

The follow-up lookup probe extracted the 1,000 encoded projection sites
in the single-model image and 1,931 in the selection image. A directory
of ranges keyed by the first byte keeps equal prefixes together. Each
lookup checks the full 16-byte identity. Groups larger than eight use
binary search. At optimization level 1 the paired median elapsed ratios
against the original tree lookup were 0.1883 and 0.1469 respectively.
All 12 pairs favored the directory on each image. These are repeated
static site inventories. They do not measure execution frequencies or
whole-VM speed. See `integrated/layout-lookup/check.py` and the candidate
patch on tree `1ac9f32018c0`. All 320 managed and pure native tests
passed. They cover equal prefixes on both sides of the scan threshold,
full-identity misses, duplicate variants, declaration order and invalid
references. See `integrated/layout-lookup/candidate/test.log`. Check
small-image projection and memory use before promotion.

The release VM on `1ac9f32018c0` grew by 20,480 bytes. All 132 probe
pairs produced the expected checksums. At 128 extra layouts the median
paired CPU ratio was 0.7663 and the candidate won all 12 pairs. The
scalar ratio was 1.0167 (four of 12 wins) and the mixed ratio was
1.0280 (three of 12 wins). A scalar-only repeat yielded 1.0090 with
11 of 24 wins. The small scalar difference is inconclusive. It missed
the criterion for advancing to full replay, so keep this version out
of the release. See `integrated/layout-lookup/candidate/audit.txt`,
`scalar/audit.txt` and `decision/run.log`.

Of the 156,002 samples, 14,028 included the aggregate descriptor cache on
the allocation path. The original per-thread cache scans its first
64 entries and never replaces them. A later layout can require a new
descriptor copy on every allocation. The candidate in
`integrated/local-descriptors` keeps the 64-entry limit, checks the
entire fingerprint and replaces entries within groups of four. The
318 managed runtime and pure native tests passed. A 128-variant test
confirmed reuse of later layouts and checked all retained variants
after collection, including rejection of a different variant. See
`integrated/profile/tls.py` for the stack counts.

On release VM tree `491948909123`, 132 pairs across 11 cases gave the
expected checksums. After 128 distinct layouts, checked addition used
4.0% less CPU time at the paired median and record construction used
5.3% less. Two projection cases with zero and eight extra layouts used
1.9% more. Keep the result diagnostic until the full replay and the
ordinary projections have been checked together. See
`integrated/local-descriptors/verify_pairs.py`.

Both VMs completed the same direct SPY replay (`635301de0521`) with
the default soft limit and 256 MiB hard limit. Both matched all 62
reference fields byte for byte, passed the economics check and wrote
empty stderr. The four-way cache (`12969ccdde0c`) took 2,060.97 s
and 1,824.94 s of CPU time at 617,100 KiB peak RSS. The baseline
(`85bbe6c21d00`) took 2,492.09 s and 2,219.28 s of CPU time at
1,335,392 KiB peak RSS. This is one concurrent pair under load.
The reverse-order pair matched the same 62 fields and economics checks.
Elapsed time fell from 1,778.37 s to 1,340.83 s, CPU time from 1,774.82 s
to 1,361.04 s and peak RSS from 1,331,016 KiB to 609,076 KiB. Validate
the cache together with shared object lookup. The packaged 900-second
gate remains open. Recheck the direct observations with `pair.py` in
`integrated/local-descriptors/replay` and `integrated/local-descriptors/repeat`.

Tree `0d559141e197` combines the shared object lookup with bounded
descriptor reuse. All 319 managed runtime and pure native tests passed.
The resulting release VM is 21,585,808 bytes, 57,344 bytes smaller
than the baseline. This measurement covers the VM alone.

On the same direct SPY image (`635301de0521`), elapsed time fell from
1,544.21 s to 1,256.15 s (18.7%). CPU time fell from 1,578.21 s to
1,286.55 s and peak RSS from 1,332,236 to 609,012 KiB. Both runs used
the 256 MiB managed limit, matched all 62 reference fields byte for
byte, passed the economics checks and wrote empty stderr. This single
concurrent pair measures the combined change. The packaged 900-second
gate remains open. Recheck with `integrated/owner-descriptors/replay/pair.py`.

All 132 alternating pairs returned the expected checksum. Median paired
CPU time fell 5.1% for scalar projection and 9.0% for record construction
after 128 layouts. It rose 2.8% for checked addition after 128 layouts,
2.6% for mixed fields and 1.6% for projection after eight extra layouts.
Keep these costs visible when evaluating the full replay. Reproduce the
ratios with `integrated/owner-descriptors/verify_pairs.py`.

Package `608a468bb019` passed all 42 prerequisites. The full build took
1,734.38 s. The 27,308,789-byte package contains the exact combined VM
and the admitted 5,722,552-byte program `7221d43f2350`. Execution reached
the 900-second timeout with no result under the 256 MiB managed limit.
The shard reported SIGTERM and both processes exited. At 897.60 s the
shard had used 857.01 CPU seconds and recorded 609,996 KiB peak RSS.
The post-run source, tool, runner and data checks passed. See
`integrated/owner-descriptors/package`.

The same-VM comparison used `a3c8458a6cc4` for both programs. Each
matched all 62 fields and passed the economics checks with the 256 MiB
managed limit. Program `635301de0521` took 1,376.05 s and program
`7221d43f2350` took 1,276.08 s. Elapsed time fell 7.3%, CPU time fell
7.1% and peak RSS fell from 617,036 to 610,544 KiB in this pair. The
newer program still needs a further 29.5% reduction in elapsed time
to reach 900 s. Only the packaged replay can satisfy the release gate.
Recheck with `integrated/owner-descriptors/programs/pair.py`.

**December 15 unified toolchain.** The locked offline release build on
tree `d38fd91aa4d9` took 1,248.31 s and peaked at 5,252,452 KiB RSS.
The CLI, VM and worker weigh 90,292,920, 21,581,712 and 9,519,360 bytes.
All six deployment tests passed. The private projection application
checked, built and ran. The three managed-case tests passed, and
selection source checking completed in 80.05 s. The selection build took
919.16 s and peaked at 4,302,236 KiB RSS. Its 38,981,762-byte package
contains a 21,581,712-byte VM, a 17,399,616-byte program and 434 bytes
of manifest and footer. The isolated tree cannot establish that the
toolchain matches the live repositories. Keep selection publication
open. See `integrated/unified/selection`.

The frozen single-model application initially failed source checking
with 186 redundant receiver arguments in implementations and 22 in
bounds. The isolated migration removed 1,012 redundant arguments in
836 of 3,731 inventoried files, including dependencies. Only Terlan
sources changed. Recheck the patch and migrated inventory in
`integrated/unified/backtest`. Preserve the original model prerequisites,
reference result, data hashes, timeout and managed limit.

The calendar tests initially passed all eight cases but covered 43 of
47 declarations. Added checks for interval length, the emission policy
across both sessions and zero omitted intervals. The frozen application
then passed all eight cases with 47/47 declarations. A separate copy
of the current Mario packages with the receiver migration passed all
nine cases with 50/50 declarations, including the projected calendar.
Only the test assertions and their binding were applied to Mario.
The coverage threshold remains 100%. See the before and after logs in
`integrated/unified/backtest/calendar`.

On tree `d38fd91aa4d9`, the frozen single-model build passed all 42
prerequisite tests. The complete build took 2,124.12 s, including
630.32 s for the compiler invocation. The 27,331,908-byte executable
contains a 21,581,712-byte VM, 5,749,760 bytes of program data and
436 bytes of metadata. The initial comparison used the prior compiler's
standard library digest. An independent export of the pinned tree
matched the new manifest and all 4,230 standard library inputs. The
Polars source, helper and pipeline hashes stayed unchanged. See
`integrated/unified/backtest/calendar/build`. Execution and verification
remain separate release gates.

The packaged runner `ed9c1246c245` timed out at 900 s with the
256 MiB managed limit. The last shard sample recorded 723.79 CPU
seconds at 897.84 s elapsed and 608,540 KiB peak RSS. The launcher
reported SIGTERM and both process handles confirmed exit. The result
and VM resource file were empty. The tool, source, data and image
checks passed again after the attempt. There is no verified result
for this package. See `integrated/unified/backtest/calendar/timeout`.

Running the same program `a9b169fb4921` directly on VM `0e8cfd53b72e`
with the same 256 MiB limit completed in 1,273.76 s (1,245.91 s user,
35.32 s system, 610,660 KiB peak RSS). All 62 fields matched the
reference byte for byte, the economics check passed and stderr was
empty. The diagnostic used a 3,600 s timeout. Reaching 900 s would
require cutting elapsed time by 29.3% on this run. The packaged
deadline remains open. See `integrated/unified/backtest/calendar/direct`
for result `12ecfb3a5ee4`, input hashes and resource measurements.

**December 15 Polars helper comparison.** Repeating that direct run with
the release helper `dfc1dd47db46` took **540.26 s** (529.90 s user,
17.43 s system, 610,576 KiB peak RSS). The VM, program and data hashes
matched the debug-helper run. Process observations confirmed the release
helper ran. All 62 fields matched, stderr was empty and the economics
check passed. This single pair shows 57.6% lower elapsed time. The direct
command retained its 3,600-second timeout. Require a separate packaged
run at 900 seconds. Logs and hashes are in `integrated/polars-release/direct`.

The frozen application validates interior bars twice and separately
walks the admitted list to its last bar. Mario's newer
`SessionReplayPlan` validates each bar once while checking both
sequence clocks and the emission policy. The controlled comparison
uses only that production file from the migrated application. All
other inputs in the 3,731-file inventory match the frozen baseline.
Keep its timing separate from admission against both live repositories.
See `integrated/unified/active-plan/plan.patch` and the two inventories.
All 42 prerequisite tests passed. The complete build target took
1,745.05 s including tests. The application build took 305.52 s and
peaked at 3,089,048 KiB RSS. Only the application source and runner
hashes changed in the manifest. See `integrated/unified/active-plan/build`
for runner `b3ead8eb9cec`.

**December 15 packaged result.** Runner `b3ead8eb9cec` (27,259,618 bytes)
finished in **674.68 s** under the 900 s deadline with a 256 MiB
managed heap limit. The entire execute target took 680.93 s. Peak
RSS was 612,904 KiB. All 62 fields matched reference `12ecfb3a5ee4`
byte for byte. All five execution hashes, the verifier and the separate
economics check passed. Stderr was empty. This establishes feasibility
on the isolated single-pass application and compiler tree `d38fd91aa4d9`.
The runner used the pinned debug Polars helper. Repeat on the pinned
release bundle with matching application sources before release sign-off.
See the [archived report and measurements](evidence/SPY_SINGLE_PASS_2026-12-15.md),
`integrated/unified/active-plan/result/result.txt` and
`integrated/unified/active-plan/execution`.

**December 15 release-helper repeat.** On compiler tree `00d8922d80eb`,
the [packaged runner](evidence/SPY_RELEASE_HELPER_2026-12-15.md) finished
in **542.34 s** with the release Polars helper and the same 256 MiB managed
heap limit. All 42 prerequisite tests passed. All 62 reference fields
matched byte for byte and the economics check passed. The application
snapshot was unchanged. The runtime and other tools changed alongside
the helper. Keep the final live-source and pinned release checks open.
See `integrated/combined/replay` for logs and execution hashes.

During 814.82 s of the paired replay, 163 samples of each worker's
last observed CPU reported frequencies between approximately 1.3 and
3.8 GHz. Both medians were 1.7 GHz. These are point samples under
concurrent load. Keep the wall-clock gate unchanged and record CPU
time separately. See `integrated/owner-descriptors/host/direct.json`.

**December 15 aggregate allocation experiment.** Tree `f0847832e626`
borrowed field words until a compact variant required a local reference.
All 318 managed runtime and pure native tests passed. The 108 paired
runs across nine cases produced the expected checksums.
Median paired CPU time fell by 13.8% for checked addition, 10.5% for
record construction and 7.9% for mixed fields. Scalar projection took
40.2% more CPU time and lost all 12 pairs. The four additional projection
cases also regressed. Keep this change out of the release candidate.
See `integrated/aggregate-copy/verify_pairs.py` and the disassembly in
`integrated/aggregate-copy/code`. The timings alone cannot identify the
cause of the change in projection cost.

The borrowed-field VM also completed the direct SPY comparison.
Both runs passed all 62 fields and the economics checks under the
256 MiB managed limit. The candidate took 2,353.43 s against 2,338.79 s
for the baseline. Total CPU time differed by less than 0.1%. See
`integrated/aggregate-copy/replay/report.json`.

Tree `651208086ecf` borrows aggregate descriptors from the registry
and fallback cache. It copies field words on the first compact reference
inside the allocation transaction. All 321 managed and pure native tests
passed, including rollback and reuse of a layout buffer whose contents
changed. See `integrated/borrow-layout`. Require paired scalar projection
and record construction results before testing this change on SPY.

All 132 pairs passed the checksum checks. Borrowing reduced median
paired CPU time by 11.4% for record construction and 11.1% for checked
addition. It increased by 1.3% for scalar projection, 2.5% for variant
access and 3.6% for projection with 128 extra layouts. The latter lost
ten of twelve pairs. Exclude this variant from the release candidate.
See `integrated/borrow-layout/audit.txt`.

Tree `47b8656b9604` added inline hints to the borrowed aggregate views.
All 324 executions returned the reference checksum. Each workload ran
twice in each of the six possible orders. Relative to the original VM,
median paired scalar CPU time rose 0.2%, record construction fell 13.7%
and checked addition fell 9.8%. Variant access lost all 12 pairs and
took 6.6% more CPU time. The four other projection cases took 5.6% to
10.5% more. Exclude this combination from the release. Reproduce the
paired summaries with `integrated/projection-view/verify.py`.

Tree `89e1489fa836` removed the object handle from the aggregate view
and shared the field decoder. All 320 tests passed and 132 alternating
pairs produced the expected checksum. Against `0d559141e197`, median
paired CPU time rose 32.2% for scalar projection and 25.3% to 37.9%
across the other four projection cases. The VM grew by 4,096 bytes.
Exclude this experiment from the candidate. Recheck the paired
measurements with `integrated/compact-view/verify_pairs.py`.

The first empty-string optimization passed 1,254 native lowering and
managed runtime tests but produced identical loop instructions in the
source probe. Median paired CPU time was 1.001 times baseline. The
literal arrived wrapped in a cast. Require the actual checked source
path and observable evaluation counts in addition to bare literal tests.
See `integrated/empty-string-first`. This attempt has no packaged result.

The revised lowering on tree `336cd9e6c434` checks the lowered literal
and reads the other operand's byte count once. All 1,254 tests passed.
The emitted source loop contains three calls instead of four. Both
operand orders of equality and inequality passed the output checks for
empty, nonempty, Unicode, whitespace and embedded NUL values. Four
side-effecting operands produced exactly four observations. All 16
alternating pairs gave the expected 500,000 result. Median paired CPU
and elapsed ratios were 0.2744 and 0.2814. These ratios apply only to
the predicate loop. See `integrated/typed-empty/observations/audit.py`.

The first packaged build attempt on this tree used a test-profile CLI
with the optimized VM and worker. After 34 passing tests, the 900-second
prerequisite timeout stopped `BoundaryMinuteExecutionCadenceTest`. The
replay never started. See `integrated/typed-empty/prerequisite-timeout`.
Repeat the complete target with the optimized CLI and unchanged limits.

**December 15 single-model retest.** On tree `7eb7b7db9dc2`, the 42
prerequisites passed. The packaged executable timed out at 900 s with
no result. Both launcher and shard exited. The workspace used a linked
Polars directory and its manifest hashed the empty input. Exclude that
attempt from release evidence. Require the actual source inventory on
the repeat. See `integrated/timeout` and `integrated/manifest` above.

The repeat verified the 78-file Polars inventory (`5f44d4cbe7b6`)
and passed all 42 prerequisite tests. The packaged runner
(`82cc752b80a6`) timed out at 900 seconds under the unchanged 256 MiB
managed limit. The VM had used 875.50 CPU seconds at 896.27 seconds
elapsed, with 1,334,856 KiB peak RSS. The launcher reported SIGTERM
and process handles confirmed both exits. The result was empty.
Inputs and tool hashes still matched after execution. Keep this gate
open. See `integrated/verified-input-timeout`.

**Optimized compiler repeat, December 15.** CLI `7a3155baf9df` from
tree `336cd9e6c434` passed the 42 prerequisites. The complete build target
took 1,802.25 s, including 367.33 s for the application build. Package
`d708c655164d` contained the same 21,643,152-byte VM, a 5,696,200-byte
program, a 373-byte manifest and a 64-byte footer. The admitted program
matched the embedded bytes. The runner timed out at 900 s under the
256 MiB limit. The shard stopped on SIGTERM with no result. The VM
resource file was empty, so the parent Make process cannot establish
VM peak RSS or CPU time. The source, tool, data and runner hashes
matched after the timeout. See `integrated/typed-empty/optimized`.

**December 15 direct VM comparison.** Both VMs ran the same extracted
program (`635301de0521`) concurrently with the same input hashes and
256 MiB managed limit. Both returned all 62 reference fields exactly,
wrote no stderr and passed the economics check. The baseline VM
(`85bbe6c21d00`) took 1,357.01 seconds and peaked at 1,335,992 KiB RSS.
The sorted layout experiment (`f6bab856d999`) took 1,269.42 seconds
and peaked at 1,335,512 KiB. This single pair used a diagnostic timeout
of 3,600 seconds. Neither time meets the packaged 900-second gate.
Keep the sorted lookup experimental. Its scalar projection probe used
1.461 times the baseline CPU time at the median and lost all 12 pairs.
See `integrated/ordered-layout/replay` and `integrated/ordered-layout/results.txt`.

The 27,382,933-byte package begins with the exact 21,643,152-byte VM.
It contains a 5,739,352-byte program, 365-byte manifest and 64-byte
footer. Service startup paths still link development dependency and
project manifest code into this CLI runner. Check service behavior
alongside CLI packaging before changing those paths. The symbol
inventory in `integrated/runner-size` measures linked code, without
assuming that removing a dependency would save all its named bytes.

The deployment control paired CLI `7a3155baf9df` with the VM from
`0d559141e197`. All six original single-executable tests passed,
including a relocated HTTP service and static asset with the compiler
and std hidden. The first harness used the wrong package version and
expected worker version `0.0.0`. Taking `0.0.11` from the workspace
fixed that mismatch without a test edit. See `integrated/persisted-service`.
Repeat on both sides of the startup change. Verify development Compose
validation, certificate paths, handler admission, shutdown, CLI and worker
execution before attributing any size change to the split.

With CLI `c83528fd4ac8` and the same native worker, both full VMs
passed the six unmodified deployment tests. The persisted startup
candidate reduced VM size from 21,581,712 to 20,201,360 bytes (6.4%).
The text section accounted for 1,108,848 of the 1,380,352 bytes saved.
The 64 focused checks included development Compose validation, TLS
paths, handler admission and dependency cleanup.

Keep the linkage check open. `link.py` failed because the candidate
retains the `dev_dependency.start_failed` message. The x86-64 audit
found a direct code reference to that message on the baseline and
none on the candidate. It also found the new runtime TLS diagnostic
referenced by the candidate. These observations cannot rule out
indirect references. See `integrated/persisted-service/size.log`,
`section-evidence.json` and `deployment/after.log`.

- [x] Restore the standalone service build. The startup change on
  `c4d33a5aedb5` passed 64 focused tests. Running `cargo check --locked
  --offline -p terlan --no-default-features --profile test --features
  serve-runtime-bin --bin terlan-serve-runtime` on that tree and its
  parent `d38fd91aa4d9` produced the same 128 diagnostics by path and
  message. See `integrated/persisted-service/compare-lean.py`. Check
  the standalone feature set with warnings denied and build the
  Makefile's `serve-runtime` profile before closing this item. Track
  the full VM size comparison separately.

  The isolated candidate `ea826691c7b3` passed the standalone check
  with warnings denied. Its parent `a858d2dcf7e0` reproduced all 128
  errors. The candidate adds this build to `release-component-feature-check`.
  Previously the editor build combined the service and LSP features,
  which allowed unused code in the reduced editor product. The service
  needs its own check. All three builds passed `make
  release-component-feature-check` in 323.23 s total. The final
  standalone check took 14.91 s after the other two builds.
  The `serve-runtime` profile built in 550.38 s and produced a
  9,330,840-byte executable (SHA-256 prefix `4ab0836fd8af`). All
  261 focused tests passed. With an empty PATH the executable served
  the relocated handler, the static asset and the handler again with
  HTTP 200 and the expected bodies. Flipping one byte in the persisted
  image prevented startup with an integrity error. See
  `integrated/serve-lean/smoke/verify.py` and the build and test logs
  in `integrated/serve-lean`. This measures the standalone binary only.

  A separate snapshot of the working checkout passed the standalone
  check with the script-only HTTP testing driver gated alongside its
  execution module. The protocol server's blocking join remains available
  to non-Unix foreground servers, tests and the embedded directory server.
  The first snapshot also omitted two required proof files. Restoring
  those files fixed the test setup. See `integrated/serve-lean/compatibility`.

- [x] Evaluate source-free deployment of persisted HTTP handlers.
  Removing the packaged handler source prevented startup even with
  the project manifest present. Removing both caused the adjacent
  project check to fail. The isolated runtime accepted both intact
  controls and rejected five changed packages. A source edit, module
  mismatch or changed source checksum required a compiler helper.
  A damaged image failed its integrity check. The handler source
  accounted for 255 of 302,499 packaged file bytes in this fixture.
  Retain it for 0.0.11. Omitting it would require a separate way to
  verify the source identity during startup. Development reload and
  source diagnostics remain unchanged. See
  `integrated/serve-lean/smoke/admission.jsonl` and `validate_sources.py`.

On 14 December the [combined VM replay](evidence/NATIVE_CALLERS_2026-12-14.md#full-replay-and-layout-search)
matched all 62 fields and passed the economics check in 1,425.32 seconds.
With the same VM, the packaged runner (SHA-256 prefix `53398aaf5094`)
timed out at 900 seconds with status 124 and an empty result. The shard
stopped on SIGTERM. Keep the execution gate open. Measure ordinary field
reads alongside collection work before attributing the shortfall to GC.

The projection decoder now recognizes each read-only request and decodes
its operands once. With VM SHA-256 prefix `aadf33234f54`, 313 managed
runtime and pure native tests passed. Across 12 alternating pairs per
[projection probe](evidence/NATIVE_CALLERS_2026-12-14.md#matching-and-projecting-an-aggregate),
median candidate/control CPU ratios were 0.967 for the variant, 0.910 for
the scalar record, 0.921 for the mixed case and 0.940 for 128 extra layouts.
Every process returned 150,000,000 with empty stderr. The benchmark uses
the same image for each pair. These ratios do not predict full SPY time.

The same decoder VM completed the full direct SPY replay in 996.12 s
(1,003.08 s user CPU, peak RSS 1,336,616 KiB) at a 256 MiB hard heap limit
and the default soft limit. All 62 fields matched the reference byte for
byte and the economics check passed. Image SHA-256 prefix `bf998891901e`,
result prefix `12ecfb3a5ee4`. This run exceeded 900 s and used the direct
diagnostic harness. Concurrent builds differed across replays. The
collector was unchanged between the decoder and control VMs.

On December 14 the repeat control (VM SHA-256 prefix `509e47039cf8`)
completed in 1,049.90 s with 1,050.04 s user CPU and peak RSS of
1,330,704 KiB. Only the VM differed in the input manifests. Both used the
same 256 MiB hard limit, CPU affinity and default soft limit. The control
returned the same 62 fields with empty stderr and passed the economics
check. The observed 53.78 s elapsed difference is a single comparison
under varying load. The direct comparison left the packaged criterion open.

The [live prefix experiment](evidence/ACTOR_LIVE_PREFIX_2026-12-14.md)
matched the original counts across 557 collections. Copying the first
unbroken run of survivors together would cover 95.17% of the copied bytes.
The candidate on tree `def5b92519bfe57b4cb2e230a0105a0afacd2cd2` passed
93 isolated tests and matched the control on 1,024 heap comparisons.
Measure this change separately against the packaged baseline below.

- [x] Verify the [packaged session-close SPY replay](evidence/SPY_PACKAGED_2026-12-14.md)
  on tree `759ed04fb53e33d6b8054a125b65fade32dcc17e`. The build target
  passed 42 tests and took 705.65 s including a 196.45 s application build.
  The release runner finished in **813.02 s** under the original 900 s
  timeout with a **256 MiB hard heap** and default 1 MiB soft limit.
  Both source identities, all 62 fields, the economics check and the
  execution checksums passed. Peak RSS was 1,330,412 KiB. This run predates
  both live prefix copying and compiler reuse of repeated field reads.
  Repeat the gate on the final release tree.

- [x] Repeat the [packaged SPY replay with live prefix copying](evidence/SPY_COLLECTOR_2026-12-14.md)
  on tree `def5b92519bfe57b4cb2e230a0105a0afacd2cd2`. The runner took
  808.20 s and 1,330,172 KiB peak RSS under the same heap limits.
  All 62 fields matched and the input and economics checks passed.
  One run per build cannot establish a repeatable 0.59% speedup.

- [x] Repeat the [packaged replay with checked field reuse](evidence/SPY_PROJECTIONS_2026-12-14.md)
  on tree `799eaeed34fbe2620f90500b6168816d29756b42`. All 42 prerequisite
  tests passed. The first run timed out during host memory pressure. With
  the same binary, 256 MiB hard limit, default soft limit and 900 s timeout,
  the retry finished in **737.15 s** with 1,330,212 KiB peak RSS. All 62
  result fields matched and the input, economics and checksum checks passed.
  Repeat on the final release candidate.

- [x] Verify the [packaged replay with the smaller Linux runtime](evidence/SPY_LINUX_2026-12-14.md)
  on tree `79c0ee34534af7d3de295e3ae659032734a26453`. All 42 prerequisite
  tests passed. The 26,644,192-byte executable ran in **748.39 s** with
  1,330,060 KiB peak RSS under the original 900 s limit. All 62 fields
  matched and the input, economics and checksum checks passed. This build
  includes checked field reuse and cannot isolate collector performance.

- [x] Reject unknown managed predicate opcodes before an operand can
  short-circuit the match. Opcode zero in a 24-byte TVMP request with
  operand zero previously returned a normal mismatch. The decoder now
  requires a type predicate without a discriminant or a variant predicate
  with one. The regression exercises all 256 opcodes at both lengths with
  an immediate operand and an unrelated managed reference. All 314 managed
  runtime and pure native tests passed on tree
  `759ed04fb53e33d6b8054a125b65fade32dcc17e`.
  The Linux x86-64 release build on Rust 1.96.0 produced `terlc`
  (88,829,624 bytes), `terlan-vm` (24,402,120), `terlan-native-worker`
  (12,560,432) and `terlan-test-orchestrator` (4,407,008). The combined
  130,199,184 bytes leaves 8,212,848 bytes under the release ceiling.
  Building the first three with warm dependencies took 293.34 s. The
  orchestrator took another 55.29 s. This measures the toolchain only.
  The [complete size check](evidence/RELEASE_EXECUTABLE_SIZES_2026-12-13.md#reproduction)
  also requires matching debug binaries.

  On tree `79c0ee34534af7d3de295e3ae659032734a26453`, the
  [Linux runtime link comparison](evidence/LINUX_RUNTIME_SIZE_2026-12-14.md)
  saved 3,355,960 bytes in the VM and 4,088,240 bytes in the worker.
  All four release binaries totaled 122,765,864 bytes. Four standalone
  deployment tests and two panic boundary tests passed. The same-input
  link comparison took longer with BFD. Keep the combined debug and
  release budget check open for the final candidate.
  The [measured tree reconstruction](evidence/MEASURED_TREES_2026-12-14.md)
  reproduces the exact four experiment trees before the trait model split.
- [ ] Document how to partition large numerical reductions. On December
  15 local debug `a7825e18d8aa` stopped Mario's Hull 19 million-path
  simulation with `pure_native_resume_budget` at 1,048,576 resumes
  during Yield. In `scripts/HullHedgePaths.terls` reproduce with
  `progress(m,n,sample(1901.0,m,n))` as the body of `report`.
  The 16,384-path control passed. Preserve the bound and explain
  progress boundaries in the diagnostic. See Mario's
  `target/hull-paths19-budget.log`.
  A second example on local `e57bd305c768` is Mario's
  `scripts/HullAveragePaths.terls`. Replace the fourth-date report
  expression in `full` with `z` and run `terlc run scripts/HullAveragePaths.terls`.
  Uninterrupted traversal of the 20-step binary tree encounters the
  same limit. Reporting each of the 16 conditional prices after its
  65,536 leaves have completed lets the whole calculation finish.
- [x] Bound uninterrupted native work across long-running actor calls. At
  `86c0b7685` the full session-close SPY gate built, but execution timed out
  at 900 seconds. A separate 3,600-second diagnostic failed after 22m09.61s
  at 547,604 KiB peak RSS with `pure_native_resume_budget` on transition
  1,048,577 during Yield. The historical isolated VM fix was absent from
  this candidate. Reset the interval after completed capability, timer and
  receive operations. Keep pending retries and uninterrupted cooperative
  yields bounded. Require the original timeout, pinned input identities and
  complete output verification. See Mario's
  `target/goal-continuation-2026-12-13/release-86c0b7685-candidate/outcome.md`.
  **December 14 verification.** Fix `18da1ed8a` resets the count on
  completed capability, timer and receive operations. The regression also
  checks that Yield, Send and Scheduling keep the count. A second test
  directs a typed send to a different actor and retries the empty receive
  three times. It checks the request, continuation, work count and single
  parked continuation each time. All 315 managed and pure native tests
  passed with this test added to the [packaged SPY tree](evidence/SPY_PACKAGED_2026-12-14.md).
  The original deadline and exact-output verification passed on that tree.
- [x] Derive parked actor collection work from the configured hard heap
  limit. The old constant used twice the 64 MiB default even when the
  operator explicitly configured a different heap size. The optimized
  diagnostic VM exhausted the default 128 MiB collection budget at 5m23.13s
  while retaining session plans. Preserve the existing default, account for
  metadata and external storage, and verify exact-budget and one-byte-short
  cases. Report any nondefault heap size alongside the replay result. See
  Mario's `target/goal-continuation-2026-12-13/runtime-optimization/diagnostic/`.
  **December 14 verification.** At `01b5f7e9f` the parked collector began
  using twice the configured hard limit. Tests confirmed a default work
  budget of 128 MiB and a 512 MiB budget at the 256 MiB replay setting.
  The [external storage regression](evidence/ACTOR_HEAP_2026-12-14.md#collection-work)
  rejected 46 bytes without changing roots or generation, then charged
  exactly 47 bytes for one object with two roots. Both regressions passed
  in the 314-test run above. The separate application deadline still applies.
  **Replay provenance, 2026-12-13:** With Mario's pinned release
  `86c0b7685` runner (SHA-256 prefix `84b535d7`), running
  `bash build/session-runner-manifest.sh verify` under both
  `TERLAN_VM_MANAGED_HARD_HEAP_BYTES=67108864` and `268435456` exits 0
  against the same manifest. This is appropriate for build identity, but
  the execute path hashes only runner.build, result.txt, resource.txt and
  stderr.txt, without recording the heap setting. Record the effective limit
  in verified execution evidence, not the build key. Test that changing it
  permits runner reuse but cannot silently relabel a configured-heap replay
  as a default-heap run. The separate diagnostic's `environment` file is
  not part of a published result.
  **Mario follow-up:** The current Mario launcher now exports the explicit
  64 MiB replay default or supplied hard limit, writes `runtime.env`, and
  binds it to `execution.sha256`. The real Make publication gate with a
  stand-in runner passed both 64 and 256 MiB with one build manifest and
  rejected substituting the other generation's heap evidence. See Mario
  `target/goal-continuation-2026-12-13/equity-bcKPzV/test.log`. This is not
  a pass of the 900s performance criterion. On the prior frozen pipeline
  the packaged capped replay passed in 29m36.61s, peak RSS 1,439,660 KiB,
  VM SHA prefix 39853e37, 256 MiB heap. Both checksum levels passed and the
  result matched the direct diagnostic byte for byte. The sealed image bcc83eca
  differs from the direct diagnostic image ed9a1f96 (21m02.98s), so do not
  attribute the difference solely to launcher overhead. See Mario
  `target/goal-continuation-2026-12-13/packaged-baseline-7chbTy/live-image-evidence`.
- [x] Reap isolated execution shards and package helpers on launcher
  cancellation. The initial 900-second run left both processes alive.
  [Cancellation checks](evidence/SPY_CANCELLATION_2026-12-14.md#launcher-cancellation)
  covered blocked stdin and the packaged SPY image after `44b95d134`.
  On December 14 the repeat with runner `53398aaf5094`, VM `509e47039cf8`
  and Polars helper `45aada8a512d` passed SIGINT and SIGTERM in both cases.
  Each launcher exited with status 1, emitted the termination diagnostic
  and produced no application output. Both descendants and their process
  group disappeared. Input and binary hashes matched before and after.
  Retest the final revision separately from self-host stage cancellation.
- [ ] Align mixed numeric equality checking with native lowering.
  In Mario trading-core Hull chapter25 PremiumTest.printed, replace
  `(x * 10000.0).round() == 1.0 * bp` with
  `(x * 10000.0).round() == bp` for `x: Float` and `bp: Int`.
  Local terlc test accepts Bool during checking then reports
  `native_ir.operator` for Float and Int operands. Reject incompatible
  equality in the checker or lower the specified mixed comparison.
- [ ] Compare inferred integer alternatives against another integer
  without requiring it to belong to the alternative set. In Mario's
  MigrationTest.liquidity, replacing `call_due(end_grade, 7)` by
  `if { end_grade == Grade.AAA -> 0; _ -> 7 }` makes `a <= cash`
  reject the value 10 with expected `7 | 0`. Similarly for 6.
  Calling the helper with an explicit Int return works. Preserve
  narrow assignment checks while comparing numeric operands.
- [ ] Resolve same-module valued union constants in lists and preserve
  their nominal type through field projection and Option capture. In
  Mario's trading-statistics package, move the declaration from
  trading.risk.credit.Grade into trading.statistics.credit.Migration
  in place of its import. Local terlc check on
  src/trading/statistics/credit/Migration.terl reports unknown value
  `Grade` and a Dynamic receiver on `[Grade.AAA, Grade.AA, ...]`.
  It also rejects both `row.initial` and the captured `Some(g)` in
  calls to `mark` with IMPLICIT_VALUED_UNION_CONVERSION. Importing
  that same declaration from its own module passes. Keep rejection
  of raw integers as a negative control.
  Second reproducer in Mario trading-core on local e57bd305c768. Inline
  the two declarations from trading.pricing.option.path.Averaging in
  place of their import in AverageTree. Running `terlc check
  src/trading/pricing/option/path/AverageTree.terl` rejects `coord(g.mean, s)`
  and reports unknown value `Mean` in `mark`. Keeping the separate import
  preserves both typed interpolation and averaging choices.
- [ ] Normalize a valued union alternative to its declared enclosing union
  identity when it is nested inside a local outer union and captured by a
  managed continuation. Mario's reduced case extracts
  `Option[Payload]` from `Result[Option[Payload], Failure]`, constructs
  `Some(payload)`, and suspends with that value. The continuation expects
  `Option[Payload]` but receives the concrete `Some(Payload)` semantic
  identity. Direct, function-returned, actor-transported, and payload-free
  controls pass. Reuse expected-field lowering during structural casts rather
  than repairing only the continuation boundary.
  **December 14 reproduction.** A local `Present(Option[Payload]) | Absent`
  also failed without a yield. Its inferred inner union put `Some` first
  and lost the `value` label. The checked layout put `None` first and
  retained the label. Using the checked identity for local and captured
  results exposed a second failure. In separate native runs
  `Present(Some(payload))` and `Present(None)` passed, while `Absent` failed
  at capture. The inferred image lacked a nullary layout under the captured
  union identity. The explicitly returned control included both layouts.
  Keep all three arms and the non-suspending control in verification.
  **Candidate result.** Compiler tree `2b106141450dc2fca83050835c972ad72830140d`
  preserves the checked case layout through a yield and emits the local
  nullary variant descriptor. All 982 NativeIR tests passed, including
  `nested_envelope_preserves_option_across_suspension`. Release-mode VM
  runs passed for all three arms separately and for the original and
  formatted versions of the suspending, non-suspending and explicitly
  returned cases. Mario's nine `validate-managed-valued-union-continuation`
  tests also passed on the preceding compiler (`1c834fa61033`). The local
  `Result` reproduction alone cannot establish this fix. Keep the independent
  `Present` and `Absent` cases for the final pinned compiler.
- [ ] Count a public union's local trait implementation once when the module
  sees its own interface. On December 14, checking Mario's
  `ExpirationStrategyLeg.terl` reported two ambiguous `validate/0` calls.
  Tracing identified one provider registered from source and again under
  its fully qualified interface name. A two-module case with an imported
  trait and one public union reproduces it. Private and record controls
  pass. Compiler SHA-256 prefix `2c3fd0b4df3f` passed the unchanged
  `make core-roman-chapter-02-test` with 26 tests and 125/125 declarations.
  Keep external providers visible and preserve ambiguity across distinct
  traits. The type checker passed 1,075 tests plus the separately executed
  release collection contract. Repeat both checks on the pinned release.
- [ ] Define source-observable behavior for non-finite native `Float` results.
  `Float.exp` can produce positive infinity, but managed allocation currently
  rejects that scalar before ordinary Terlan control flow can classify it.
  Either represent IEEE non-finite values consistently or return a typed
  arithmetic failure; never abort before source classification. Preserve a
  finite control and positive/negative infinity and NaN regressions.
  **December 14 validation.** The
  [managed ABI](../runtime/TVM_NATIVE_DATA_ABI_SPEC.md) requires finite
  binary64 values. The candidate adds `checked_exp()` and `checked_log()`
  receivers returning `Result[Float, FloatArithmeticError]`. They classify
  overflow, a logarithm at either signed zero, and negative arguments before
  invoking the primitive. The adjacent inputs 709.782712893384 and
  709.7827128933841 straddle exponential overflow. All 38 Float tests
  (24/24 declarations), five property tests and 16 generated JavaScript
  assertions passed. Mario's unchanged `reproduce-managed-nonfinite-float`
  still fails on the strict `.exp()` call with `TVMF/8`. An isolated
  consumer using `.checked_exp()` passed both maximum-rate tests. Keep the
  source contract open until the actual consumer and candidate agree.
  With the receiver fix above, an isolated Chapter 2 consumer propagated
  the overflow to `ContinuousCompoundingFailure.NON_FINITE_FACTOR`. Its
  maximum signed rate regression and all 26 existing tests passed with
  125/125 declarations covered. The original Mario checkout is unchanged.
  **December 15, ordinary arithmetic.** Mario Hull 19 on local debug
  `a7825e18d8aa` also needs checked multiplication, addition, subtraction
  and division. In `FinancingTest.invalid`, passing `1e300 * 1e300` into
  a function that checks `x - x == 0.0` aborts with
  `error[arithmetic_overflow]: native Float operation produced a non-finite value`
  before the function can return `None` (Mario `target/hull-financing19.log`).
  Provide a typed failure path as for checked exponential. Include large
  finite controls and tiny positive divisors. The ledger currently bounds
  inputs and balances before arithmetic.
- [x] Resolve valued union patterns and return constants together when
  both types are declared locally. On 2026-12-14 Mario Chapter 7 and this
  isolated module reproduced the failure with local debug compiler
  `8571910f` under `terlc check src/trading/Control.terl` in a package
  with namespace `trading`.

  ```terlan
  module trading.Control.
  pub type Component: Int = PLAN = 1 | CHECK = 2.
  pub type Evidence: Int = POLICY = 1 | REVIEW = 2.
  pub element(evidence: Evidence): Component ->
      case evidence {
          Evidence.POLICY -> Component.PLAN;
          Evidence.REVIEW -> Component.CHECK
      }.
  ```

  The checker reported unknown constructor patterns, unknown value
  `Component` and `IMPLICIT_VALUED_UNION_CONVERSION` despite explicit
  alternatives. Moving the first declaration into `trading.Component`
  and importing `trading.Component.{Component}` passed the same check.
  Cover both arrangements and preserve rejection of raw integer returns.
  **Smaller Chapter 8 reproducer.** A second union and pattern matching
  are unnecessary. With only the local `Component` declaration above,
  `pub element(review: Bool): Component -> if { review -> Component.CHECK; _ -> Component.PLAN }.`
  also reports an unknown value and implicit conversion on the same binary.
  The affected consumer returns a delinquency band from a date comparison.
  **Follow-up on 2026-12-14.** With the branch checks from `fe9ef160b`
  on tree `ae786952af8cd3508ddfcc23e0906a97d26db5f8`, the local case,
  local if and imported controls passed. Direct, if and case returns of
  raw integers each failed with `IMPLICIT_VALUED_UNION_CONVERSION`.
  Adding a binding still breaks a valid local return. The following
  body fails with the same diagnostic even without the conditional,
  using just `let b = review; Component.CHECK`.

  ```terlan
  pub element(review: Bool): Component ->
      let b = review;
      if { b -> Component.CHECK; _ -> Component.PLAN }.
  ```

  With `AgingBand` declared locally in an isolated copy of Chapter 8,
  `ReceivableTest` reproduced this after `let days = due.days_between(cutoff)`.
  Check the continuation and each reachable failure result, preserving
  rejection of raw integers and constants from a different union.
  **Test environment correction.** The initial `native_ir.unresolved_call`
  for `std.core.Int.checked_add/2` came from running a detached compiler
  without its standard library. Providing the matching `share/terlan/std`
  next to the same compiler fixed all four controls (field, chained,
  repeated and module calls). With the original imports, all eight
  `CashControlTest` and seven `ReceivableTest` cases passed using fresh
  caches. Chapter 7 also passed all eight tests with the local declaration.
  Chapter 8 still rejected the local `AgingBand` after the binding.
  No arithmetic or native receiver change was required.
  **Binding verification.** On tree `ee614f1e41341f96d35a8147f10b29123c7dc0ae`
  all six positive controls passed, and each of the four integer
  controls produced `IMPLICIT_VALUED_UNION_CONVERSION`. The five focused
  tests covered shadowing, other union owners and failure clauses. All
  1,757 related tests and the separate release collection contract passed.
  Fresh isolated runs of the same Chapter 7 and 8 tests passed all 15
  cases with imported declarations and all 15 with local declarations.
- [x] Clarify construction inside the defining module when an opaque type
  has more than one validated factory. On 2026-12-14 in Mario's
  `packages/trading-core`, local debug `terlc test tests/trading/literature/warren/chapter13/ParticipationTest.terl`
  rejected `Ok(DividendYield(value))` inside `class_yield` when
  `pub opaque type DividendYield = ExactRational.` had a same-named
  two-amount constructor (replace `trailing_yield` with that constructor).
  The same wrap inside the constructor succeeds. The error at the whole
  factory declaration says “expected 2..2 args, found 1” in
  `target/ch13-own2.log`. With two named factories the same wrap succeeds
  in both. Specify whether the public constructor intentionally shadows
  the internal wrapper elsewhere in the module. If so, document the named
  factory pattern and diagnose the specific wrap site. Preserve rejection
  of raw fractions across the module boundary.
  **December 14 verification at `4fd16d513`.** The same-named constructor
  owns calls outside its own body, including calls in sibling factories.
  The [grammar reference](../grammar/README.md) documents the two named
  factories. All five original Chapter 13 tests passed in a copy of
  `trading-core`. Changing only the first factory to the same-named
  constructor pinpointed `DividendYield(value)` at line 62, column 12
  inside `class_yield`. A separate module returning an `ExactRational`
  directly still failed with the expected nominal type mismatch.
- [x] Preserve scalar tuple bindings across a nested call during native
  lowering. On 2026-12-14 Mario's local debug 0.0.11 compiled the
  Chapter 12 `TimeValue` module with `check`. From `packages/trading-core`,
  `terlc test tests/trading/literature/warren/chapter12/ValueTest.terl`
  failed under `native_ir.call_profile_missing`. In the original
  `trading.time_value.TimeValue`, `factors` and its recursive helper
  returned `Option[{Int, Int}]`. The relevant body of `table_factors` was
  `case factors(rate, periods) { None -> None; Some({unit, sum}) -> table_pair(unit, sum) }.`
  where `table_pair` returns `Option[{ExactRational, ExactRational}]`.
  The primary error was `native_ir.variable: unknown scalar variable unit`.
  Binding `Some({unit, sum})` in a `when` before constructing the rationals
  also failed. Inlining `unit div 10_000_000 + round_digit(unit)` in the
  constructor gave `native_ir.operator` on the division operand instead.
  See Mario's `target/ch12-value{,2,3}.log`. Replacing the internal pair
  with a private `Factors` record and passing its two fields to the same
  helper ran all five tests, including both ten-period schedules. Require
  agreement between tuple and record forms and keep the public tuple result.
  **December 14 verification.** The [Chapter 12 native replays](evidence/MARIO_TUPLE_2026-12-14.md)
  passed all five tests in each of the record, nested tuple call, `when`
  and inline division forms. Tree `684c9a942` includes the lowercase
  `unit` pattern fix from `02136b287`. Repeat on the final candidate.
- [x] Investigate same-module unwrapping of an opaque pair containing
  the module's own record. On 2026-12-14 the local debug `terlc 0.0.11`
  rejected Mario's Chapter 17 helper for completed jobs. Running
  `terlc check Sheet.terl` on this reduction reports `type_mismatch`
  at the final expression of `details`, expected `(probe.Sheet, Int)`
  and found `probe.Sheet.Finished`. Making the helper public gives the
  same result. A pair of two integers with a same-module accessor passes.
  Mario uses a named record for the job sheet and count. Check whether
  qualification of a nominal tuple member interferes with owner access.
  Preserve rejection of external unwraps.
  **December 14 verification.** Loading the module's own public interface
  qualified the record in the result signature but left the local spelling
  in the revealed representation. Tree `7c2737bc9` rejected the reduction
  below at 5:39 with both cold and warm caches. Tree `247f11e17` qualified
  both sides after owner access was established. Its test-profile compiler
  (`93694a136b94`) accepted both runs. A separate `probe.Outside` module
  still received two type mismatches when returning a `Finished` as
  `{Sheet, Int}` and doing the reverse. A different module's same-shaped
  `Sheet` also remained distinct. The focused suite passed 45 tests, the
  broader suite passed 1,772 and the separately run collection contract
  passed. Repeat with the final release tools.

  ```terlan
  module probe.Sheet.
  pub struct Sheet { cost: Int, }.
  pub opaque type Finished = {Sheet, Int}.
  pub (sheet: Sheet) wrap(n: Int): Finished -> Finished({sheet, n}).
  details(x: Finished): {Sheet, Int} -> x.
  pub (x: Finished) total(): Int ->
      let {sheet, count} = details(x);
      sheet.cost + count.
  ```

- [x] Identify wrong method arguments when the receiver and arity already
  match a unique imported method. On 2026-12-14 Mario's local debug compiler
  checking `terms.table_price(annual)` with `terms: BondTerms` and
  `annual: BasisPointRate` reported “no receiver method” and listed the
  receiver module as a candidate. Name the expected `PeriodicRate` and
  actual `BasisPointRate` at the argument. A direct return of the same
  invalid substitution in `RejectedDebt.terl` gives the useful type pair.
  **December 14 verification.** In a downstream probe against Mario's
  `trading-core`, tree `453e91f68` underlined only `annual` at 11:23 and
  reported expected `trading.time_value.PeriodicRate` and found
  `trading.domain.primitives.BasisPointRate`. The valid call using a
  `PeriodicRate` produced no diagnostic. The test-profile compiler
  (`f7c23c71a7b1`) emitted identical cold and warm diagnostics. Recheck
  this and the payroll case with the final release tools.
- [x] Point structural implication failures at the offending argument.
  On 2026-12-14 run the local debug `terlc check src/validation_reporting/RejectedPayroll.terl`
  from Mario's `validation/financial-reporting`. The two calls to
  `hourly[Card => {hours: Int, hourly_rate: StatementAmount}]` correctly
  fail for `MissingRate` and `UnscaledRate`. Both diagnostics highlight the
  import at 7:48 instead of the calls on lines 24 and 35. The second
  failure gives the expected and actual field types but omits the field
  name and record. Preserve both rejections, identify `hourly_rate` and
  the concrete argument type in each, and distinguish the call sites.
  **December 14 verification.** The same compiler highlighted `card` at
  24:12 and 35:12 in the unchanged payroll fixture (`67917f9735e5`).
  Both messages named `hourly_rate` and the affected record. The latter
  required `trading.reporting.StatementAmount` and found `Int`. All five
  rejections remained, including three unchanged diagnostics. Cold and
  warm output matched. Five diagnostic tests and 1,774 broader tests
  passed, along with the separately executed collection contract.
  A second example in the same directory is `RejectedCenter.terl`.
  The missing `income` field on `NetOnly` is diagnosed correctly, but
  the highlight is on the `dupont` import at 11:91 instead of the row
  passed to `dupont(row, assets)` on line 37.
  **Downstream binary check.** Mario's December 14 debug executable
  (SHA-256 prefix `f0e86dc9a09467b`) still highlights the imports in
  both cases. The same build points to 11:34 in `RejectedLean.terl`
  for the missing `conversion` field on `Incomplete`. Include the
  `chart` argument of `cell_entries(chart, run)` at 48:18 in the
  next candidate replay. All four intended rejections in that file
  were present. Compare the installed binary with the verified build
  before treating this as a source regression.
- [ ] Improve diagnostics for a failing script assertion. In Mario on
  2026-12-14 the local debug compiler `8571910f` running a `.terls` file
  with `import std.io.Console.{println}.`, `check(): Bool -> let _warning =
  println("specific diagnostic"); false.` and `assert(check()); Unit.`
  emitted only `error[pure_native_failure]: native actor 1 failed: native_failure:1`.
  Using `eprintln` preserved the text. Keep the failure exit code, identify
  the assertion and source location, and test the handling of buffered output
  on failure. Mario's two catalog scripts use standard error for diagnostics.
  **December 14 verification.** Reproduced on the Linux release tools
  (compiler SHA-256 prefix `8ed07b51`). Candidate tree `3005c087d` delivered
  the buffered line, reported `script.branch:7:1: assertion failed: assert`
  and exited 1. The guard uses the original call span and logical module
  name. It leaves assertions in value positions alone. The process test
  verifies both buffered and streaming runs, including no output from the
  unreachable tail and no duplicate stderr. Six integration tests, 25
  focused unit tests and 577 syntax tests passed with native codegen.
  The suites overlap. Repeat on the pinned release.
- [ ] Make format-then-parse preserve nested expression context. The formatter
  has rewritten a valid `case` inside a Boolean expression into invalid
  `and when` syntax and has corrupted equivalent validation bodies. Add
  round-trip regressions before treating formatter output as authoritative.
  The [December 14 native round trips](evidence/MARIO_BOUNDARIES_2026-12-14.md#boolean-operands)
  passed for the nested option case and tuple operands under `and`, `or`
  and equality. Repeat with the pinned candidate.
  Also check indentation after a successful `when` in a function followed
  by multiple `let` bindings. On 2026-12-14 Mario's local debug compiler
  `8571910f` printed the first binding as `(let` and subsequent bindings and
  the final expression at column zero. It remained executable. The accounting
  fixtures now bind intermediate values inside the `when` instead.
  **December 14 verification.** A multiline initializer reproduced the
  indentation bug in a function and a case arm. On tree `f665562e5` the
  formatter preserves binding depth in both, with 590 syntax and shard
  tests passing. Of 347 sources containing `when`, 346 formatted stably.
  The remaining self-host corpus input already failed parsing at
  `person#Person.name` on the control. Compared all 164 changed syntax
  trees with source spans removed. All matched. Reflowed the 163 files
  affected by this fix, leaving one independent Boolean grouping change
  untouched. Repeat the parse and native checks on the release candidate.
  **December 15, wrapped Boolean operands.** Mario's local debug 0.0.11
  still loses indentation inside a long call after `and`. Reproduce with
  `terlc fmt --write` on a script containing the following function.
  The formatter starts `matches(` after eight spaces and `and `, indents
  each argument by only four spaces and prints the closing parenthesis
  at column zero. Preserve the operand's indentation on closing and
  indent the arguments one level further. Mario's `CheckVocabulary.terls`
  binds the long string to a name to avoid this layout.

  ```terlan
  matches(value: String, expected: String): Bool -> value == expected.
  check(value: String): Bool ->
      value != ""
          and matches(value, "warren-13,B-24,Total notional amount of outstanding derivatives,reported_derivative_notional")
          and value != "unknown".
  ```
- [ ] Add logical-row resume to `terlan-polars` identified CSV cursors. A
  receiver on the identified cursor/source must reopen at a validated parsed
  data-record offset while preserving the private snapshot and SHA-256 source
  identity. Cover zero, batch-boundary, final-record, EOF, negative,
  past-EOF, and quoted-multiline offsets. Reopening at row zero and discarding
  records in Mario is not an exactly-once recovery contract.
  [Package revalidation](evidence/MARIO_BOUNDARIES_2026-12-14.md#reopening-an-identified-csv-cursor)
  found the receiver in `terlan-polars` at `d64730a`. The older helper lacks
  the operation. Verify the matching helper in the release bundle.
  On 14 December the smaller Linux release tools also passed the three
  cursor tests, external sealed error check and 85 tests across 34 groups
  using this [Polars helper](evidence/MEASURED_TREES_2026-12-14.md#package-cross-check).
  The helper was a debug build. Repeat the tests with the release bundle.
  The [package checks](evidence/PACKAGED_ARGUMENTS_2026-12-14.md#package-checks-on-the-same-compiler)
  repeated all 85 tests at `166cde6` after migrating the native declarations.
  **15 December release helper.** Linux compiler tree `d38fd91aa4d9` and
  the release build of Polars `166cde6` passed the three cursor tests,
  external sealed-error example, eight native cursor tests and all 85
  Terlan tests across 34 groups. The 213,916,864-byte helper has SHA-256
  `dfc1dd47db465840b9ccac7f445c66cfb9cbeb0a66b60fb4c5e44e6bef96f38a`.
  Verify the actual bundle still contains the tested helper and repeat
  the cursor checks against the installed tools before closing this item.
- [x] Connect `Persistable[State]` to an operational typed std/VM persistence
  capability. A supervised `Persistence[State]` must atomically checkpoint and
  restore typed state with sequence and schema identity, reject semantic/schema
  drift, and exclude native handles and actor-local resources. Requiring Mario
  to erase typed checkpoint state manually into `Bytes` does not satisfy this
  contract.
  **December 14 baseline.** On release tree `684c9a942`, a call to
  `actor.snapshot(schema, 1, state)` rejected an explicitly denied record.
  It accepted a wrapper around that same record, `Process[Int]`,
  `Message[Int]`, `Resource[Int]`, a generic box of a process, and a record
  holding `List[{Int, Process[Int]}]`. Preserve acceptance of ordinary data,
  a box of integers and a local data record also named `Process[T]`.
  These probes exercise type checking. They do not exercise storage or
  prove that the VM can restore the state.
  **December 14 candidate checks.** On tree
  `fbac33d6cd6e4bc15a1a0c132f26e492d98b43d2`, all seven prohibited
  values were rejected and all three data controls were accepted on both
  cold and warm checks. The trait suite passed 26 tests. The broader run
  passed 1,777 tests and the separately selected collection contract passed.
  On tree `07fd920c29c3b672e36843c1cf59aad9e1c5a8d3` all 21 store tests
  and 472 related VM tests passed. These cover sequence regression, replay
  across a checkpoint, bounded staging and rollback before publication.
  All nine `VmSupervisorRuntimeTest.terl` cases passed cold and warm,
  including a crash and replacement using the byte API.
  Tree `ff3967fce2cbbfffa2a63dc333e1ed90a8e05e68` rejected an aliased
  Polars CSV cursor, a list of identified cursors and an identified frame
  at `actor.snapshot`. Seven forbidden cases and three accepted controls
  had identical cold and warm diagnostics. A local `CsvBatchCursor` record,
  bytes and a list containing maps and sets remained valid. The 27 trait
  tests, 1,778 broader checks and separate collection contract passed.
  This evidence covers the existing snapshot descriptor API only.
  **December 14 operational validation.** Exact tree
  `d6d2e87af0984c572b060c63a7bcbb5cf7f8a61d` passed the typed checkpoint
  gate locally. A generic record with no field mentioning its parameter
  previously lost its type on binding. Restoring a snapshot inside a third
  `when` guard also lost the layout of an applied record. The four generic
  probes, all nine existing supervisor tests and `VmTypedPersistenceTest`
  passed cold and warm with the test-profile compiler. The replacement
  process acquired a fresh capability, recovered sequence 7 under Stock
  version 2, and read both a scalar and a list of tuples from the state.
  A second native test rejected a different name, version and same-shaped
  nominal state before and after replacement.

  Fresh executables sharing a single 364-byte store rejected a renamed
  field, a changed scalar type and a changed nested tuple type with the
  same module, state name and schema. The negative control expecting
  rejection of the original type failed as intended. Both original readers
  succeeded and the store SHA-256 stayed unchanged (`c9fd8bd90f3e`).
  External cold and warm checks rejected Polars frame and cursor handles,
  a forged binding and a mismatched state, and accepted a plain record.
  The focused 8 tests, 23 structured-case tests, 21 store tests and 618
  related tests passed. Repeat with the pinned release tools before shipping.
- [ ] Preserve native intrinsic ownership for receiver-form std operations and
  publish test success markers only after native planning, lowering, and
  execution succeed. The reduced `Process.send` receiver regression previously
  lowered the declaration's `native` marker as a lexical variable, then wrote
  a cached success marker despite failure. Revalidate both receiver and module
  forms on the release candidate and prove a failed phase cannot become a warm
  cached success.
  **December 14 verification.** With the [Linux release tools](evidence/LINUX_RUNTIME_SIZE_2026-12-14.md)
  on tree `79c0ee345`, Mario's unchanged `validation/receiver-process-send`
  passed `terlc check tests`, executed once and reused one successful module
  on the second `terlc test tests`. Replacing both sends with
  `Process.send[Int]` and `Process.send[EchoCommand]` gave the same result.
  Module calls without explicit type arguments failed source checking.
  Four separate source-valid variants failed twice with no `.success` files
  after either invocation. They used a parameterized test, a file occupying
  `_build/test-aot`, an expanding recursive callback rejected during lowering,
  and a mailbox assertion expecting 43 instead of 42. Removing the build,
  lowering and assertion faults without cleaning led to real execution
  followed by cache reuse in each case. The original failure did not
  reproduce. Keep the final release candidate rerun open.
- [ ] Make self-host stage cancellation own and reap its complete worker tree.
  Timed-out interface/backend cache stages have left CPU-bound workers
  reparented to the user service manager because descendants use independent
  process groups. Add intentional timeout regressions proving no descendant
  PID, process group, temporary stage, or cache publication survives success,
  failure, timeout, or parent exit.

  **Linux stage validation, December 14.** An isolated session survived
  SIGTERM on the original launcher and wrote to the shared cache 0.7 s
  later. On tree `8861db54e47cdd956cf5cb64bb4fbd6f250286c7`, the
  [stage owner](../../crates/terlan-process-owner/README.md#linux-self-host-stages)
  reaped adopted descendants and kept worker writes in private directories.
  The first live cancellation also revealed abandoned VM seal files. The
  owner now supplies a private temporary directory to each build. A successful
  build publishes validated artifacts. Cancellation, abandoned workers and
  failure leave the prior published stage and cache intact.

  All 55 process-owner unit tests and the launcher integration test passed.
  Ten further runs covered timeout, worker and adapter failure, false
  success with unjoined workers, caller exit and launcher SIGKILL. A real
  seed compiler (SHA-256 prefix `3aa5e726447e`) compiled a minimal
  `self_host.Main` module. Cancelling separately during
  `interface-cache-units` and `backend-cache-units` returned 143, left
  none of the observed PIDs or temporary files and published no cache.
  A successful cold build and warm hit retained identical file identities,
  lengths and timestamps across 15 outputs. This covers Linux image stages.
  Repeat with the pinned candidate, including the full bootstrap. The shell
  fallback on other platforms has no equivalent child subreaper.

## Release exit

0.0.11 is not ready while compiler planning remains unbounded or opaque, while
the certified callable and ownership contracts above remain incomplete, or
while publication can discover an unplanned late gate or repeat validated work.
The release makes no self-hosting authority claim. Publication reuses successful
exact-revision results and does not rerun unchanged work.
