# Shared generated-parser entry validation

The EBNF source, metadata, expression, pattern, and type entries now share one
generated LR automaton. Internal markers select fragments without changing the
source language. The source adapter preserves fragment roots, lexical spans,
embedded-pattern offsets, and implicit EOF diagnostics under trailing trivia.

The baseline is compiler candidate `e033a1263ee9f0cf67c0f06efb5b47bb27712f04`.
Its four automata generated 178,989,678 bytes of Rust. The shared entry generates
82,876,464 bytes, a 53.7% reduction. The isolated production integration build
reported 31.621 seconds of LALRPOP generation. A subsequent combined contract
test build/run took 1:57.73 wall time with 5,732,592 KiB maximum process RSS.
These are shared-machine observations, not controlled clean/warm release
benchmarks or proof that the full release budgets are met.

Validation:

- 23 grammar, 48 grammar-validation, 5 generator, and 16 source-parser tests pass.
- Clippy passes for all targets in those four crates with canonical-program
  enabled and `-D warnings`; a test-only nested token type now uses an alias.
- All 5,399 tracked Terlan sources/scripts plus 111 fragment cases match baseline
  acceptance and debug-tree/diagnostic hashes: 5,391 accepted, 119 rejected.
- The new permanent regression covers all fragment entry roots, leading/trailing
  trivia, UTF-8 EOF byte offsets, and incomplete fragments. Existing tests retain
  embedded-pattern offsets, source/script policy, and large-module stack checks.
- Contract summaries and phase-fixture fingerprints were regenerated using the
  grammar crate's `contract_artifact` example and the existing typed artifact
  generator. No phase payload or acceptance expectation was changed.

Reproduce the committed contract tests without building the compiler crate:

```sh
CARGO_INCREMENTAL=0 cargo test --locked \
  -p terlan-grammar -p terlan-parser-generator \
  -p terlan-grammar-validation -p terlan-source-parser \
  --features terlan-grammar-validation/canonical-program
```

Generation metrics are emitted to the generated-parser Cargo build output as
`generation-metrics.txt`. Session logs and comparison manifests are retained
under `target/parser-entry-probe/`; those disposable files are not release
artifacts. Full compiler integration and release performance gates remain
separate requirements.
