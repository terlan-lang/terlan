# Explicit container imports in direct-AOT fixtures

Full admission of candidate `117c85ee` reached workspace integration execution:
38 tests passed and three failed because the shared `direct_aot.terl` fixture
used undeclared `Map`, `Set` and `Bytes` types. The fixture now imports `Map` and
`Set` from `std.collections` and `Bytes` from `std.vm`.

The exact three failing integration tests pass after that fixture-only change:

- `direct_aot::terlan_consumer_executes_descriptor_bearing_tvm_image`
- `direct_aot_local_shard::native_image_transitions_execute_on_the_local_shard`
- `managed_continuation_aot::managed_values_survive_every_supported_suspension_graph`

The focused workspace invocation compiled in 2.35s and executed those three
tests in 31.59s. Other workspace harnesses selected zero tests; their filtered
results are not counted as coverage. Evidence is retained under
`target/compiler-push-2026-12-12/direct-aot-imports-workspace-tests.log`.
The initial package-only attempt was stopped because it selected a different
dependency feature graph and rebuilt the compiler. Full admission still needs
to pass on the final candidate tree.
