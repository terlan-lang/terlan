# Bound named grammar alias expansion

The shared-entry parser still generated 82,876,464 bytes of Rust. The EBNF
adapter inlined bounded named productions as well as token aliases; repeated
uses multiplied their alternatives into thousands of action functions.
Reducing the expansion-cost ceiling from 32 to 16 preserves the contextual
aliases and leaves larger compound productions as ordinary LR reductions.
The authored EBNF, scanner, tree construction, and runtime parser API are
unchanged. No handwritten grammar or parsing fallback is introduced.

Validation targets met:

- Production generation succeeds without conflicts and emits 32,113,307 bytes
  of Rust, a 61.3% reduction from the shared-entry baseline. Production build
  metrics recorded 9.600 seconds for generation, versus the previous 31.621.
- All 92 parser-contract tests pass: 23 grammar, 48 grammar-validation,
  five generator, and 16 source-parser tests. This includes the existing
  contextual alias fixture and source spans, fragments, and stack behavior.
- All-target Clippy for these four crates passes with warnings denied.
- The same 5,510-input corpus used for the shared-entry change produces identical
  acceptance and complete tree/diagnostic hashes against the saved baseline
  executable. Input SHA-256 digests are unchanged before and after comparison.
- The generator regression keeps small aliases inline but rejects a three-token
  compound whose alternatives would exceed the new expansion ceiling.

The rebuild/test command completed in 35.58 seconds with maximum process RSS
2,696,920 KiB. The preceding shared-entry observation was 1:57.73 and
5,732,592 KiB. These shared-machine incremental-build observations are not a
controlled clean-build benchmark or proof of the complete release budget.
Full compiler admission and hosted CI remain required for the final candidate.

Reproduce the contract checks from the repository root:

```sh
CARGO_INCREMENTAL=0 cargo test --locked \
  -p terlan-source-parser -p terlan-grammar-validation \
  -p terlan-grammar -p terlan-parser-generator \
  --features terlan-grammar-validation/canonical-program
CARGO_INCREMENTAL=0 cargo clippy --locked \
  -p terlan-source-parser -p terlan-grammar-validation \
  -p terlan-grammar -p terlan-parser-generator --all-targets \
  --features terlan-grammar-validation/canonical-program -- -D warnings
```

Local logs and corpus evidence are in `target/parser-entry-probe/`:
`alias-sixteen-contract-tests.log`, `alias-sixteen-clippy.log`,
`alias-sixteen-input-digests.json`, `alias-sixteen-reference-results.tsv`, and
`alias-sixteen-results.tsv`. More aggressive ceilings were rejected after the
existing alias fixture exposed a grammar conflict; its acceptance was preserved.
