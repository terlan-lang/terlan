# Restore orchestrator source headroom

Full admission of `b8def68fa` built the exact compiler successfully, then rejected
`terlan-test-orchestrator/src/lib.rs` at 1,011 lines against the 1,000-line hard
limit. The local-concurrency CLI and thread-budget parsing now live in their own
module; `lib.rs` is 983 lines. Execution policy and the limit are unchanged.

All 295 orchestrator unit tests and strict all-target Clippy pass after moving
the helpers. Logs: `target/compiler-push-2026-12-12/concurrency-module-tests.log`
and `concurrency-module-clippy.log`. The earlier rejection is retained in
`candidate-twenty-one-admission.log`. Full admission must be retried on this tree.
