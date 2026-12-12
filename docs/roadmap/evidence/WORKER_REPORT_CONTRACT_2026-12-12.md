# Worker report export-count contract

Hosted Compiler CI on `6c0ee0520` passed source preflight and compiler-harness
preparation, then library shard 11 failed in
`worker_lifecycle_events_write_native_boundary_report`.
The report correctly contained ten PostgreSQL exports after `batch_execute`
was added; the test still expected the literal count nine.

The regression now compares the report count with the admitted PostgreSQL
worker manifest's export inventory. It still checks complete reporting,
manifest identity, correlated and unmanifested dispatches, worker classes,
resource lifecycle events, and released credits. Adding a legitimate operation
no longer requires synchronizing a separate numeric assertion.

Hosted failure: run `48981116549`, job `150657177334`.
The original log is retained at
`target/compiler-push-2026-12-12/ci-library-shard-11-6c0ee052.log`.
All 218 NativeBoundary tests pass under native-codegen, including worker
lifecycle reporting and independent manifest-operation coverage. Evidence:
`target/compiler-push-2026-12-12/worker-report-contract-final-tests.log`.
The generated native facade has a different inventory (12 functions including
begin/commit/rollback, versus ten worker contracts including transaction).
It is not the input described by this report. Independent metadata tests verify
worker-operation coverage; the report test verifies that inventory survives
serialization. Full hosted validation of the corrected candidate remains required.
