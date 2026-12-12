# Order release closeout after both contract prerequisites

Parallel integration validation exposed a missing Make dependency: release
closeout waited for the thread-sanitizer contract but could run before the
platform-matrix contract's self-test. The instrumented production graph requires
both before release-self-test. Depending on scheduling, it failed early instead
of reaching the leaf whose failure the regression intended to inject.

The closeout target now declares both prerequisites. Make still owns target
sharing and executes each leaf once. No test assertion or failure gate was
weakened. Missing-leaf diagnostics now identify the injected leaf.

A new regression deterministically failed against the original prerequisite
list, then passed with the dependency added. All 105 orchestrator integration
tests pass at the normal test concurrency, including serial/parallel production
Make execution, every injected leaf failure, and the repaired parser-policy
fixture. Strict all-target orchestrator Clippy also passes.

Logs under `target/compiler-push-2026-12-12/`:
`closeout-ordering-baseline-test.log`,
`closeout-ordering-integration-tests.log`, and `closeout-ordering-clippy.log`.
Full compiler candidate admission and hosted release checks remain pending.
