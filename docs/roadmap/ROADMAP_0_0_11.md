Status date: 2026-12-09
Terlan 0.0.11 makes compiler development sustainable. Bounded compilation
performance, compiler correctness, and predictable publication are production
release requirements. Self-hosting continues in parallel as experimental work;
it is not a build, commit, release-candidate, or publication prerequisite.
- [x] Report current and process-peak RSS at every enabled frontend,
  type-checking, closure, native-planning, code-generation, linking, and test
  phase boundary and in long-running planning heartbeats.
- [ ] Report reachable declarations/providers, generated native units, helper
  reuse, cache hits, and attributed invalidation reasons.
- [x] Compile focused tests from their transitive import closure rather than the
- [x] Compile pre-commit compiler binaries, Clippy, and affected Rust tests
  under the single `validation-union` feature graph so Cargo reuses one
  library and test harness instead of rebuilding incompatible feature sets.
- [x] Stop immediately with an attributed phase and resource diagnostic when a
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

## P11-2: Parallel self-hosting development

This track preserves forward progress without placing an incomplete compiler
on the production critical path. Rust `terlc` remains the release authority.
Self-host targets are invoked explicitly and cannot be prerequisites of normal
validation or publication. Authority transfer is a later release decision made
only after the self-hosted compiler is functional and convergent.
- [x] Add `Int.checked_mul_div` with widened, overflow-safe intermediate
- [x] Add atomic bounded file reads that enforce their allocation limit across
- [x] Include type providers and transitively imported non-test support
- [x] Make a type import admit its provider's receiver and static operation
  namespace while keeping unqualified calls behind explicit function imports
  and constructors behind explicit value imports.
- [x] Include type-only imports and transitively imported non-test support
  modules in focused test compilation without adding test roots to package
  coverage ownership.
- [x] Preserve declared generic parameter order across source and package
  interfaces, including explicit type arguments whose result parameters do not
  occur in value arguments.
- [x] Refine output-only generic parameters from imported trait implementations
  during source inference and native specialization.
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

the certified callable and ownership contracts above remain incomplete, or
while publication can discover an unplanned late gate or repeat validated work.
The release makes no self-hosting authority claim. Publication reuses successful
exact-revision results and does not rerun unchanged work.
