# Bound local full-suite shard concurrency

The full local hook launched all fourteen library owners concurrently. Each
owner can launch eight isolated fast-unit harness processes, so the aggregate
could reach 112 harness processes before fixture subprocesses. The failed local
admission run observed nearly 100 simultaneous harnesses on 24 logical CPUs,
high CPU contention and disk exhaustion. It was stopped and does not provide
an admission receipt.

The orchestrator now reports a local owner limit from available parallelism,
its existing eight-process width and the requested test-thread budget. On this
host the query returns three. Larger explicit thread budgets reduce concurrent
owners. Small hosts retain at least one owner; hosted single-owner execution is
unchanged. The hook waits for an owner before exceeding that limit, runs every
shard, collects every child status and requires all shard receipts before final
closeout. The test inventory, phase deadlines and failure gates are unchanged.

Validation:

- All 295 orchestrator unit tests passed.
- Strict all-target orchestrator Clippy passed.
- Hook regressions passed, including real mock child processes checking bounded
  concurrency, complete shard selection, draining after a failed shard, rejection
  of invalid/query-failed limits, and the final shard-receipt requirement.
- The actual query returned `3` on this 24-CPU machine.
- The broader integration run passed 103 tests and failed one stale parser-policy
  fixture referring to removed `lalrpop-parser-parity-check`. That independent
  failure remains a validation target; the full suite is not claimed green.

Logs: `target/compiler-push-2026-12-12/local-shard-concurrency-{tests,hook-tests,clippy}.log`.
The failed older admission is recorded in `candidate-fourteen-closeout.json`
and `candidate-fourteen-admission.log` in that directory.

A clean full run must still measure elapsed time and peak resources. This fix
bounds harness-owner multiplication; it does not establish a total bound on
fixture subprocesses or prove the 0.0.11 ten-minute release target.
