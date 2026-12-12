# Focused Rust test ownership

The full candidate admission stopped after the bind tests because it derived
`ts_dom_generator_test::` from a source filename. The declaration actually uses
`#[path = "ts_dom_generator_test.rs"] mod tests;`, so the strict runner correctly
rejected a selector matching zero tests.

The small test-orchestrator crate now follows Rust module declarations, including
path aliases, nested modules, literal includes, and item-preserving wrappers. It
intersects source ownership with the test inventory compiled for the selected
feature profile. Existing changed files without a compiled owner fail closed;
removed files continue to select broader lanes without producing stale filters.
Changed parent test modules subsume their changed partitions.

The hook lists and runs tests under matching features. PostgreSQL's live test
module explicitly excludes `serve-runtime-bin`, which is part of
`validation-union`; it therefore uses the separate
`--no-default-features --features native-codegen,postgres-libpq` profile. The
strict zero-test runner remains in place for every executed selector.

Validation:

- All 293 orchestrator library tests passed, including four new ownership tests.
- Orchestrator all-target Clippy passed with warnings denied.
- Git hook shell regressions passed, including deleted files, feature separation,
  and propagation of inventory, resolver, and test failures.
- The 18 previously unmatched files in the union profile resolved against the
  existing 9,062-test candidate inventory. Five partition selectors collapsed
  under their changed parent.
- All 71 staged union-profile test paths resolved successfully (including removed
  paths), yielding 57 distinct selectors.

This inventory audit used the previously built candidate harness; it is not a
claim that the final candidate passed full admission. PostgreSQL execution and
full compiler integration remain requirements of that admission and hosted CI.
