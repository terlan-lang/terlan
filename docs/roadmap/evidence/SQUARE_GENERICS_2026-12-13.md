# Square-bracket generics validation

## Language contract

Declare each parameter once. A colon attaches bounds to a name and a plus
joins obligations on the same name. The order of binders still determines
the order of explicit arguments. Trait arguments retain their own order.

```terlan
pub (receiver: Router) forward[R: Route[R, Input], Input](destination: R, value: Input): Int ->
    destination.route(value).
```

The [executable EBNF](../../grammar/TERLAN_SYNTAX_SPEC.ebnf) owns the
change. Angle-only parameter lists, separate constraint lists and angle
type arguments now fail during parsing. Comparisons keep their usual
meaning. A constant such as `const N: Int` still declares a kind.
The formatter, interface printer and binding generators emit the same
parameter list. The self-hosted parser and editor grammar were updated too.

## Focused validation on December 13

The isolated compiler was built from `977175fbc` with the syntax patch.
Its SHA-256 was
`d5f6bfb7164701e684072d0c55106f857249c515e151fc87979db0e2b9971809`.
The syntax contract fingerprint was `fnv1a64:e80178e41165e95f`.
The compiler commit also includes the intervening generated CSS correction
in its parent. Repeat release qualification against the final candidate.

| Check | Result |
| --- | --- |
| EBNF and generated contract | 295 definitions, zero undefined or unreachable symbols, zero strict findings, artifacts in sync |
| Grammar, parser generator, generated parser, lexer, syntax lowering and type fuzzing | 212 passed |
| Focused compiler tests including interfaces and bindings | 1,120 passed, one ignored |
| Phase contracts | Six passed, including golden comparison |
| Tree-sitter | 111 corpus cases passed and package smoke check passed |
| Self-hosted parser probes | Nine passed |
| Polars `86d715f` | 63 declarations migrated, source and formatting checks passed, 84 native boundary tests passed in 34 groups |
| Ndarray `e4ab237`, OpenCV `d9ae836`, PyTorch `7ae7c88` | `terlc check src` passed against each package's tracked sources |
| Mario | 146 declarations migrated in 76 files, four generic trait consumer tests passed |

## Admission

Compiler commit `d5c89aa8a` passed the full local hook on tree
`7a85193f9e8068ad83d2f813610947e2dd6517d7`. All 14 Rust library shards
passed with 9,109 tests discovered and 12 explicitly ignored. Workspace
integration tests, editor packaging, the 111 editor cases, generated
bindings, negative API contracts and the ten release manifest tests
passed. Polars commit `86d715f` followed the compiler push.

Semantic checks were corrected in `fd1979a4c`. The receiver changes in
`2b6ada93c` passed 2,755 compiler tests with one ignored. All 14 library
shards and 43 compiler integration tests passed in the local hook for the
supervised stream fix in `f4712674d`.

[Hosted run 49138610157](https://github.com/terlan-lang/terlan/actions/runs/49138610157)
passed 28 jobs. Both compiler support jobs reached their 900-second limits.
Both jobs repeated the dedicated release feature check and the CSS build.
The source checks reached the language fixtures. The test job passed the
snapshot tests before timing out. This run does not certify the release.

## Validation latency

The full hook for tree `7a85193f9e8068ad83d2f813610947e2dd6517d7`
passed all 12 tests in `compiler/semantic/src/semantic/RelationsQueryTest.terl`
in 145 seconds. That exceeds the hook's 60-second warning threshold. The
timing trace reports 60.217 seconds for native image generation and 51.770
seconds for execution. The machine was also compiling several applications.
This observation does not isolate a grammar regression.

- [ ] Repeat the batch with timing enabled on an idle host. Record cold and
  warm image construction, execution, elapsed time and peak memory. Keep the
  same 12 tests and the original warning threshold.

## Separate receiver candidate

The grammar change alone reproduced the original local implementation
failure. The checker assigned the same free variable to distinct local
valued unions in explicit arguments. Inferred calls could also find an
empty declaration entry before the local implementation. The receiver
candidate keeps the declared names and indexes the implementation by its
dispatch identity. Lowering preserves the primitive `Unit` in that identity.

With receiver evidence restored, directly supplied `Some(1)` and `None`
still failed on the reduced router. The subsequent inference change keeps
ordinary calls and explicit arguments authoritative. On a failed inferred
call it requires a concrete argument from the same bound, checks the
payload against each available union and retries with a unique refinement.

The combined diagnostic compiler had SHA-256
`cbeab689f7ff7486933e6db74c35d8c1d8ead7a7eb325e102170ccad41b9ac35`.
Type checking and HIR tests passed 1,147 cases with one ignored. They
include both implementation orders, conflicting payloads, ambiguous
absence and explicit type arguments. All six tests in
`tests/language/receiver_owner` passed, including a separate provider,
literal `Unit`, direct alternatives and the explicitly typed control.
The bar driver passed nine tests with coverage of 35 of 35 declarations.
The session driver passed four tests with coverage of 49 of 49 declarations.
The debug session run took 16m00.85s and peaked at 4,181,056 KiB alongside
other builds. These focused tests do not measure full-history replay.

The original resume test expected three decisions after reopening. An
isolated probe confirmed that only this assertion failed. Opening, the
active bar's hold, pre-close and the next open each count once. The closing
observation and finalization preserve the count. The revised test asserts
the sequence 1, 2, 3, 3, 4 and still checks the two fills, six observations,
final equity, positions, state and error paths. No trading logic changed.

## Imported receiver validation

The target strategy and member replay suites each passed two tests and
covered five of five declarations. The local projection passed before
the application did. The provider emitted a method identity containing
`Named(Unit)` while a separately compiled call contained
`Named(std.core.Unit)`. Local calls could mask this difference.

The combined diagnostic compiler with SHA-256
`316eca868d7562707d46f7e3d11589ee3e087300e64c34768c757a13ef143506`
canonicalizes the imported name at dispatch. The isolated imported test
failed before that correction and passed afterwards. All seven receiver
tests passed together. Mario's unchanged `session-strategy-bar-test`
passed four tests covering all 14 declarations.

Four copies of the original projection probes returned 7 with literal
Unit, integer setup, no setup and an ordinary receiver. The three router
probes used the new binder spelling and a test assertion on the return
value. Direct Some, direct None and a typed argument each returned 1.
The compiler rejected a Bool parameter receiving a projected Int and
a String payload supplied to an Option of Int.

The combined type checker, HIR and execution shard subset passed 1,159
Rust tests with one ignored. Strict Clippy passed. The application stream
integration test and the four existing process isolation tests passed.
A separate live MCP peer completed 34 checks with the combined tools.
The semantic fixture used one source and did not exercise the large
resource pagination gate.

## Independent comparison portfolio

The Mario swarm constructor requires an independent equal-weight portfolio.
The runner supplied only the adaptive portfolio. Both begin with the same
immutable cash state. Each subsequent transition uses that portfolio's own
prior close and queued allocation. Either failure stops the transition.

The combined receiver compiler from before the imported Unit correction
passed `session-swarm-runner-test`, covering all six runner declarations.
The test verifies that the comparison already has fills on day four while
the adaptive portfolio remains in cash. It also compares uninterrupted and
resumed checkpoints, including both portfolios. This run took approximately
23 minutes on a busy machine. It is a small synthetic workload.
The standalone equal-weight test also passed with two of two declarations
covered on the combined compiler. It compares long-flat and signed exposure
using the same unranked signals.

## Reproduction

Run these checks from the compiler root with the candidate toolchain.
The Rust regression in
[structs_and_macros.rs](../../../crates/terlan/src/compiler/syntax/parser_decl_test/structs_and_macros.rs)
checks legacy heads, nested angle types and comparisons.

```sh
cargo test --locked -p terlan-grammar -p terlan-grammar-validation \
  -p terlan-parser-generator -p terlan-generated-parser -p terlan-lexer \
  -p terlan-syntax-lowering -p terlan-type-fuzz
cargo test --locked -p terlan --lib -- compiler::syntax:: compiler::hir:: phase_contract
(cd tests/language/receiver_owner && terlc test src tests)
(cd tree-sitter-terlan && npm ci && npm run check && npm run check:cli)
```

In the Polars checkout use the matching native helper and run
`terlc fmt --check src/polars/DataFrame.terl`, `terlc check src` and
`terlc test test`. In Mario run `terlc test tests` from
`validation/generic-trait-consumer`. Check the receiver intersection
consumer separately. It also exercises local implementation visibility
and type inference, which have independent compiler regressions.
