# Read-only interface verification with syntax reuse

Full admission of `b319c9c` failed
`commands::interface::tests::interface_check_rejects_missing_and_corrupt_bundles_without_writing`.
Opening a persistent syntax cache implicitly from an interface lookup directory
created the otherwise missing output directory during `interface --check`.
The existing assertion exposed a real side-effect regression; it was retained.

Commit `3d3d2d9` makes writable syntax retention an explicit argument to source
interface-graph construction. Project checks open and pass the bounded cache.
Interface verification, interface extraction, Core export and read-only interface
loaders do not infer write permission from a lookup path. This preserves current
graph resolution and source/dependency drift checks.

The regression additionally verifies that an explicit nonexistent lookup cache
is not created and that checking an existing corrupt bundle adds no sidecar or
syntax database. All nine interface-command tests pass (9.39 s); all 51 related
check, interface-loading and Core-emission tests pass (17.05 s). The shared
compiler test harness built in 2m07s. These results do not replace full admission.

Evidence under `target/compiler-push-2026-12-12/`:
`readonly-interface-cache-tests.log`,
`readonly-interface-cache-related-tests.log`,
`candidate-forty-admission.log`, `candidate-forty-failure-evidence.json`, and
`candidate-forty-failed-run-metrics.json`.

The failed admission lasted 969.52 seconds, exceeding the 15-minute release
ceiling before broad library shards. Partial-run samples observed a largest
single descendant RSS of 7,889,100,800 bytes and summed descendant RSS of
8,029,155,328 bytes. Summed RSS double-counts shared pages; sampling started
after bootstrap began and brief independent probes overlapped. These are local
diagnostic observations, not certified release peaks or latency results.
