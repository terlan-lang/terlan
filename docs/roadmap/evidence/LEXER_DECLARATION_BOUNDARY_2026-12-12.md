# Lambda projection across declaration boundaries

The pending lexer boundary correction has a distinguishing regression against
candidate `bbfd6893afbfdd05f9fa9659d4d4ad8e7b714648`.

A previous declaration ending with `if`, `case`, or `try` can be mistaken for
the clause owner of a later implementation body. The earlier regression with
an immediate lambda passes without the correction: the method-body arrow masks
the incorrect owner. A statement separator before the lambda resets that state
and exposes the defect:

```terlan
check(): Unit -> if { true -> Unit }.
pub impl Handler[Feed] for Feed {
    (source: Feed) endpoint(): Endpoint ->
        let ready = true;
        producer(() -> None).
}.
```

This is a lexer projection fixture, not a standalone typechecked program.
Before the correction it finds zero lambda openings instead of one. Stop the
backward clause-owner scan at a declaration-ending dot, preserving tight dots
used in qualified names. The new regression exercises all three preceding
clause forms and checks the exact lambda source offset.

Validation on 2026-12-12:

- Baseline distinguishing test: fails, zero openings instead of one.
- Corrected `cargo test -p terlan-lexer`: 32 tests passed.
- `cargo clippy -p terlan-lexer --all-targets -- -D warnings`: passed.
- Rust formatting applied to both changed files.

Logs are retained under `target/compiler-push-2026-12-12/` as
`lexer-sequenced-clause-baseline.log`, `lexer-sequenced-clause-fixed.log`, and
`lexer-sequenced-clause-clippy.log`. These focused checks do not replace full
candidate admission or establish release readiness.
