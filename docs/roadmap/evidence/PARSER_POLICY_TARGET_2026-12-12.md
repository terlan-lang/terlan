# Parser execution-policy integration target

The EBNF migration replaced `lalrpop-parser-parity-check` with
`syntax-parser-check`. The hosted-release execution-policy fixture still looked
up the removed rule, so it failed before exercising execution policy.

The fixture now uses the current target while retaining checks that the actual
production recipe executes the explicitly serialized compiler syntax tests and
propagates injected producer failure. The focused integration test passes.

The broader integration rerun passed 103 tests but exposed a separate intermittent
ordering failure in `every_hosted_release_leaf_failure_fails_the_aggregate`.
The closeout target depends on the thread-sanitizer contract but not the platform
self-test, although the fixture requires both before release-self-test. Its
isolated rerun passed; the broader run remains failed and the dependency is a
separate validation target.

Logs under `target/compiler-push-2026-12-12/`:
`parser-policy-target-focused-tests.log`,
`parser-policy-target-integration-tests.log`, and `hosted-leaf-failure-repro.log`.
