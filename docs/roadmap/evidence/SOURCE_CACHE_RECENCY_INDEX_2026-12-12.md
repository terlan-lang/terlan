# Source cache recency index

Add a covering SQLite index on `(used, identity)` so cache-hit recency updates
and least-recently-used eviction do not scan the payload table. Publication,
checksums, transaction boundaries, retention limits and producer behavior remain
unchanged. Opening an existing owned database installs the index idempotently.

A local probe copied the frozen standard-reuse cache for each of four alternating
runs. Each run committed 300 recency updates individually, matching the current
cache policy. Unindexed runs took 0.9266 and 0.9257 seconds; indexed runs took
0.3157 and 0.3213 seconds. SQLite reported a covering-index lookup for `max(used)`.
The copied database grew by 24,576 bytes. The original database hash was unchanged.

This measures metadata updates only, not compiler latency or the five-second
warm-check release gate. The full compiler benchmark must be rerun after build
admission. Probe details, input hash and query plans are in
`target/compiler-push-2026-12-12/syntax-cache-recency-index-probe.json`.

Validation: all 16 source-cache tests pass, including recency across reopening
and eviction; strict all-target Clippy passes. Logs are retained as
`source-cache-recency-index-tests.log` and `source-cache-recency-index-clippy.log`
in the same evidence directory. Full compiler admission remains pending.
