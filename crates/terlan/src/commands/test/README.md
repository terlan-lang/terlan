# Test Command Internals

This directory owns `terlc test`, the command that discovers Terlan `@test`
and `@benchmark` declarations and executes them against the selected target platform. The
implementation is centered on a formal-pipeline compile followed by the
compiler-owned VM runner, hosted Wasm runner, or JS profile validation. The
command must not invent a host-side test model that bypasses CoreIR.

## Responsibilities

- Parse command-local test flags such as `--target terlan-vm`, `--target js`,
  `--target wasm`,
  repeated `--name <test_function>` selectors, `--emit-test-manifest <path>`, and
  `--emit-test-result-manifest <path>`.
- Select VM-native `@benchmark` declarations with `--bench`, with optional
  `--warmup <count>` and `--samples <positive-count>` controls.
- Compile the complete selected VM test image without executing it when
  `--no-run` is selected.
- Compile the source module through the formal compiler pipeline.
- Discover and validate `@test` function declarations from syntax output.
- Execute supported tests through the Terlan VM runner.
- Emit checked Wasm artifacts and execute boolean test exports through the
  maintained hosted runtime.
- Validate JS-target tests through the formal JS profile path until runtime JS
  execution is promoted.

## Public Surface

- `run`: command-router entry point used by `main.rs`.

No helper is public outside this module unless a neighboring command needs the
same behavior. Private helpers still document their inputs, outputs, and
transformations.

## Core Model

The command treats Terlan tests as normal source declarations with metadata.
Native assertion adapters preserve the expected and found values from the same
evaluation and include them in text output and result manifests when a comparison
fails. Standalone assertion statements in a test are checked in order, and a
failed statement cannot be hidden by a later successful assertion. Boolean
assertion helpers remain ordinary values when used as predicates.
Test discovery happens after formal syntax parsing and before VM execution or
target validation. The public runtime runner is the compiler-owned Terlan VM
lane.

The JS path is currently validation-only. It compiles the selected test module
through the JS target profile, validates `@test` declarations, and emits the
same manifest/result artifact shape as runtime runners. It does not execute
browser, worker, Node, or Oxc runtime code. Its output marks tests as
`NOT EXECUTED`, records `not_executed` statuses and counts with zero passes,
and exits nonzero with `error[test.js.execution_unavailable]`. Neither valid
compilation nor a literal `true` body is execution evidence. Release validation
must not count these entries as supported API coverage.

The command accepts no path or one or more explicit test files and directories.
With no path, `terlc test` uses the project `tests` directory. Each directory
discovers `*Test.terl` files recursively in deterministic order. Directory VM
tests compile the project closure once and link every changed test module into
one native suite image; they never rebuild the project once per test file.
Successful VM results and JS validation results are content-addressed by the
compiler revision, target, project source closure, native helpers, and the
individual test module. Unchanged modules are skipped. Coverage, benchmarks,
explicit `--name` selections, and `TERLAN_TEST_FORCE_RERUN=1` always execute;
`terlc clean` removes the local result evidence. A multi-path file request groups
files by project, compiles each selected test's reachable import closure into one
native suite per project, and evaluates coverage once from the combined project
images. Directory runs with unfiltered coverage compile the complete project
graph. With explicit coverage roots, each test group compiles its reachable
modules and the coverage report includes every declaration in the requested
roots, including uncalled declarations. The runner resolves all explicit
paths before it starts project services or prepares an executable.
Failure in one project does not prevent
the remaining paths from reporting their results. Repeated `--name` flags
select an exact `@test` subset after discovery and compile one shared source and
native application closure. Manifest output flags require exactly one path
until an aggregate manifest format is promoted.
`--bench` changes the selection category to `@benchmark`; benchmarks are not
run by ordinary test commands and currently execute only on `terlan-vm`.
`--no-run` performs discovery, type checking, native closure planning, and
image construction, then exits without starting the VM. It cannot be combined
with coverage, benchmarks, non-VM targets, or result manifests because those
contracts require runtime evidence.

The main flow is:

1. Parse the optional source paths and optional target selector.
2. Reuse unchanged successful module evidence, then compile changed sources
   through formal syntax, HIR, typecheck, and CoreIR phases.
3. Validate annotated test declarations.
4. Optionally emit a source-level test discovery manifest for release gates and
   runner integrations.
5. For the VM runner, merge reachable project, standard-library, and test
   CoreIR at compile time, emit one application-native image, discard
   executable compiler IR, and execute every selected zero-arity test through
   that admitted image.
6. For the Wasm runner, emit the same artifact contract as `terlc build` and
   execute selected boolean exports through `terlc run` machinery.
7. Optionally emit a source-level test result manifest with pass/fail outcomes.

Important invariants:

- `terlc test` must execute through the Terlan VM by default.
- Unsupported targets fail before execution or validation with an explicit
  diagnostic.
- `--target js` requires a compatible `--target-profile`: `js.shared`,
  `js.browser`, or `js.worker`; the VM profile is not silently changed.
- `--target wasm` selects `wasm.core`; missing hosted runtimes and unsupported
  ABI signatures fail rather than being recorded as validation-only passes.
- The VM runner accepts public zero-argument tests and reports unsupported
  runtime forms through stable VM diagnostics. Scalar, managed, and mixed
  selections all use `PureNativeExecutionShard`; no selection constructs an
  evaluator or retains executable CoreIR.
- Benchmark warmup and sample calls reuse the admitted AOT image and VM shard.
  Timing excludes compilation, image loading, and warmup, and reports native
  minimum, median, and p95 nanoseconds. Every sample must still return `true`,
  so performance cases retain a correctness assertion.
- The opt-in test manifest records source path, Terlan module name, selected
  target, selected target profile, discovered test names, and source spans. It
  is a compiler/runner artifact, not a replacement for normal test output.
- The opt-in test result manifest records the same source/target identity plus
  pass/fail/not-executed counts, per-test statuses, messages, execution nanoseconds,
  and source spans. Execution timing excludes compilation and image loading.
  Native runs also record each test's entered callable IDs, encoded as strings
  to preserve all 64 bits, and a declaration index with compiler-input hashes.
  The index is bound to the digest of the executed image; changed image bytes
  are rejected. Index membership alone does not indicate execution, and failed
  tests cannot provide passing API coverage. JS validation and Wasm runs have
  no native callable evidence. These records support coverage reconciliation;
  they do not supply the complete public declaration or supported-target inventory.

## Integration Points

- `formal_pipeline`: compiles source through the canonical compiler path.
- `commands::artifacts`: collects imported file, template, and markdown inputs.
- `runtime::vm`: owns compiler-checked test execution for the public VM lane.
- `commands::wasm_runtime`: owns hosted Wasm execution and result validation.
- `manifest`: owns source-level test manifest JSON, result manifest JSON, and
  in-memory pass/fail report shapes.
- Target profiles: JS validation uses `js.shared`, `js.browser`, or `js.worker`
  profile checks without runtime artifact execution.

## Native-Only Gate

`make tvm-aot-test-consumer-check` runs passing and failing Boolean tests
through the VM and checks the generated runtime manifests.

## File Layout

- `mod.rs`: command argument parsing, formal compilation, test discovery,
  target runner dispatch, and directory traversal.
- `suite.rs`: project-grouped VM/JS directory orchestration, shared native
  suite construction, and content-addressed successful-result reuse.
- `manifest.rs`: serializable manifest/result artifacts plus in-memory
  pass/fail report construction and rendering helpers.
- `process_runner.rs`: generic bounded process execution helpers used by
  test-only reference runners.

## Edge Cases

- No discovered `@test` declarations is a command failure for now because the
  command is intended to validate a test-bearing module.
- A test returning `false` fails the run.
- A test returning anything other than `true` or `false` fails the run with a
  stable test-result diagnostic.
- `--coverage` reports runtime-backed source-declaration coverage for project
  source roots. Standalone runs include every selected file and directory.
  Reordering the inputs preserves the percentage. Generated specializations
  and continuations count toward their owning declaration.
  `--coverage-threshold` makes the percentage a command gate. Repeated `--coverage-source <file|dir>` options restrict the
  denominator to explicitly owned production sources. Their executable
  declarations count even if a test filter excludes every caller. The
  compiler preserves receiver projections in coverage images. Ordinary
  builds and tests retain their usual optimizations.
- `TERLAN_CALLABLE_COVERAGE_FILE` enables append-only callable hit collection
  across server and test processes so integration traffic can contribute to
  the same declaration report.

## Destruction And Cleanup

Temporary test workspaces are removed when the command finishes. If cleanup
fails, the command does not mask an earlier test failure.

## Types And Interfaces

`TestArgs`
: Parsed command-local arguments: source paths, target runner, selectors,
  benchmark controls, declaration-coverage policy, and manifest outputs.

`TestTarget`
: Supported target runner selector. `terlan-vm` executes VM artifacts, `wasm`
executes Wasm artifacts, and `js` validates JS-profile test modules without
runtime execution.

`DiscoveredTest`
: Validated source-level test metadata needed to invoke a backend function and
report user-facing results.

`TestDiscoveryManifest`
: Serializable test-runner metadata emitted by `--emit-test-manifest`; owned by
`manifest.rs`.

`TestDiscoveryManifestEntry`
: Serializable metadata for one discovered source-level test.

`TestResultManifest`
: Serializable test-runner result metadata emitted by
`--emit-test-result-manifest`; owned by `manifest.rs`.

`TestResultManifestEntry`
: Serializable execution result for one discovered source-level test.

`TestRunReport`
: In-memory aggregate pass/fail report produced by VM execution or
JS validation; owned by `manifest.rs`.

`TestRunResult`
: In-memory result for one executed source-level test.

`TestRunStatus`
: Stable pass/fail status vocabulary for result artifacts.

## Testing Notes

- Unit tests cover argument parsing, annotation detection, return-type checks,
  manifest serialization, and test result rendering.
- Integration validation should run `terlc test`, `terlc test --target wasm`,
  and `terlc test --target js`
  against release fixtures after changes to profile validation or the runner.
  The
  `formal-0-0-1-test-runner-manifest-check` gate protects manifest metadata,
  `formal-0-0-1-test-runner-result-manifest-check` protects result metadata,
  and `formal-0-0-1-test-model-behavior-check` exercises VM behavior on
  passing fixtures.
