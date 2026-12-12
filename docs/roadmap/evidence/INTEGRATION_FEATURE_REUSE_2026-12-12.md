# Integration compiler feature reuse

Candidate `117c85ee` passed all fourteen library shards, then exhausted disk
while building workspace integration targets. Its integration command selected
`cargo test --profile dev --locked --workspace --test integration` without the
`terlan/validation-union` feature used for compiler bootstrap and library tests.
That selects a different compiler feature graph and requires another compiler
library build. The failed admission is retained in
`target/compiler-push-2026-12-12/candidate-twenty-six-admission.log`.

Both the local workspace integration owner and the hosted Terlan integration
owner now request `terlan/validation-union`. Their package and test selections
are unchanged. The support-only owner still excludes Terlan and does not request
its features. Dedicated feature-profile gates remain separate.

Validation: all 296 orchestrator library tests pass, including the owner
partition and compiler harness argument contracts. Formatting and whitespace
checks and strict library/test Clippy pass. Logs are retained in the compiler checkout under
`target/compiler-push-2026-12-12/orchestrator-integration-union-*`.

This establishes matching requested compiler features, not identical Cargo
fingerprints or a measured speedup. Workspace dependency feature unification
can still require different artifacts. Full admission and resource measurements
remain required; the earlier disk failure is not counted as a passing gate.
