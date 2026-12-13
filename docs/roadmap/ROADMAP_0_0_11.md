# Terlan 0.0.11 executable roadmap

Status date: 2026-12-09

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

- [ ] **Contextual inference.** Resolve direct union alternatives through a
  unique applicable trait contract. Preserve concrete receiver results through
  grouped bindings and native lowering. Execute the literal Unit, Some and None
  regressions, reject ambiguous and incompatible calls, and check providers
  independently of their consumers.
- [ ] **Implementation owners.** Bind `Self` to the exact implementation target.
  Validate direct, imported and generic owners before migrating owner-only
  trait parameters. Preserve independent arguments, including cross-type
  conversions. Reject mismatched owners and obsolete public arities.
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
- [x] Compile pre-commit compiler binaries, Clippy, and affected Rust tests
  under the single `validation-union` feature graph so Cargo reuses one
  library and test harness instead of rebuilding incompatible feature sets.
- [ ] Keep a warm focused source check below 5 seconds and 256 MiB peak RSS,
  and a cold focused source check below 15 seconds and 384 MiB peak RSS.
  Report discovered, loaded, reused, and invalidated interfaces plus attributed
  cache misses. Rechecking an unchanged source and dependency closure must not
  parse or reload unchanged interfaces.
- [ ] Keep a focused native regression below 30 seconds and 1 GiB peak RSS, and
  a broad release-candidate compiler gate below 5 minutes and 4 GiB peak RSS.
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
and prefers explicit `.terli` contracts over sibling implementations. The
deterministic closure algorithm lives in the existing planning boundary: its
complete 14-test crate gate finishes in 0.52 seconds at 195 MiB, and its 795
regions, 50 functions, and 447 lines have exact 100% coverage. Parsing and
interface publication remain thin compiler adapters; directory coverage still
prepares the complete package by design.

Hosted validation now separates typed orchestration from compiler eligibility.
Classification, source preflight, and candidate-plan generation reuse the
newest compatible typed script runner. One compiler-suite preparation owner
restores the shared Rust cache, builds the exact candidate tools, and prepares
the library harness; downstream owners can only consume that exact cache. This
removes the former classification-time compiler build and its later duplicate.
The compiler crate uses 64 development/test codegen units so low-core hosted
runners do not link and retain 256 fragments while still exposing parallelism.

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
- [ ] Demonstrate that an unchanged self-hosted unit is compiled once per
  source/dependency identity, not once per command or test root.

## P11-3: Correctness and runtime prerequisites

The primary tracks must exercise and close these release-blocking contracts;
application-level workarounds do not satisfy them.

- [x] Add `Int.checked_mul_div` with widened, overflow-safe intermediate
  arithmetic and complete boundary coverage.
- [x] Add atomic bounded file reads that enforce their allocation limit across
  concurrent file replacement.
- [ ] Add bounded, correlated, monitor-aware request/reply through a stable
  supervised service reference across physical process replacement.
- [x] Preserve concrete generic receiver identity through field projection,
  chained receivers, imported trait results, and applied generic records.
- [ ] Lower exhaustive products of receiver-returned options, branch-local
  options, and valid recursive union constructors without semantic-ID drift,
  scalar/native-profile failure, or compiler stack overflow.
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

- [ ] Generate one deterministic candidate plan from the exact commit,
  toolchain, target, features, manifests, and reachable inputs. Local
  validation and CI execute that same plan.
- [ ] Order candidate-sensitive contracts before broad platform validation so
  source, interface, dependency, generated-output, and packaging drift fails
  before expensive compilation.
- [ ] Cache successful steps by their complete declared inputs and outputs.
  Reuse is allowed only after validating that identity; unchanged successful
  work is not rerun later in the same publication or remotely.
- [ ] Give every step one owner. The plan rejects duplicate compilation,
  download, formatting, test, report-generation, packaging, and artifact
  validation work rather than merely reporting it.
- [ ] Enforce the 10-minute ordinary target and 15-minute hard ceiling locally
  and in CI. Every long phase emits attributed progress, time, current/peak
  RSS, work counts, and cache decisions; budget exhaustion terminates that
  phase immediately.
- [ ] Keep publication read-only until every candidate contract has passed.
  Tagging and release creation consume the already validated exact artifact;
  they do not rebuild or reinterpret the candidate.
- [ ] Make every remote failure reproducible through one printed local command
  using the same candidate plan and inputs. Platform-only failures remain in
  the final platform lane and cannot invalidate platform-independent results.
- [ ] Remove any gate whose result neither protects shipped behavior nor
  produces actionable release evidence. Generated counts, inventories, proof
  hashes, and manually synchronized reports cannot block publication.

## Release exit

0.0.11 is not ready while compiler planning remains unbounded or opaque, while
the certified callable and ownership contracts above remain incomplete, or
while publication can discover an unplanned late gate or repeat validated work.
The release makes no self-hosting authority claim. Publication reuses successful
exact-revision results and does not rerun unchanged work.
