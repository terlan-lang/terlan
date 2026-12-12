# Preserve the converted parser tree without copying

The EBNF module boundary constructed a new output from cloned declarations,
then replaced that new root with the original converted root. Every module,
interface and script parse therefore copied and immediately destroyed an entire
syntax tree whose contents were never observed.

Construct the output envelope directly with the existing converted root. Keep
the schema, grammar identity, module identity, spans and children unchanged.
Recognition, conversion and validation still run before constructing the output.

A debugger sample of the browser DOM fixture stopped in recursive syntax-tree
destruction from this envelope function. A second sample showed standard-library
interface parsing during JavaScript source linking. The copy is a confirmed
inefficiency, but removing it alone does not establish that the independent
480-second DOM shard timeout is fixed.

Validation: all 20 compiler syntax-boundary tests passed, including the full
migration corpus scorecard, module declarations, interface parsing, source spans,
lexer errors and diagnostics. Test execution took 16.33 seconds after a 1m53s
compiler harness rebuild. Strict native-codegen compiler-library Clippy also
passes. No end-to-end speedup or release-budget compliance is claimed.

Debugger observations are retained under `target/compiler-push-2026-12-12/` as
`dom-profile.log` and `dom-profile-caller.log`. The earlier failed admission is
`candidate-twenty-two-admission.log`. Both HTTP native-execution fixtures passed
unchanged together in 48.849 seconds; `http-integration-pair.{json,log}` records
that independent ownership-fix validation.
