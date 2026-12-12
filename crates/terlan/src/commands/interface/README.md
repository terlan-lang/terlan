# CLI `interface` Command Internals

This directory owns the `terlc interface` command runtime. The implementation in
`mod.rs` converts checked `.terl` source into the transactional binary
`interfaces.typi` bundle consumed by downstream compile phases.

## Responsibilities

- Parse command-local interface arguments.
- Read one or more `.terl` source files.
- Parse source through the formal syntax-output path.
- Validate declarations and their dependencies through the shared formal pipeline.
- Publish every generated module interface in one atomic `interfaces.typi` bundle.

## Public Surface

- `run`: command entry point called by the top-level CLI router.

Public methods or values exposed to callers include `run`.

## Core Model

`main.rs` owns global argument parsing and passes command-local strings plus
`CliState` to this module. This module owns interface extraction and one atomic
cache-generation update.

The main flow is:

1. Collect and parse the source paths, rejecting duplicate module identities.
2. Resolve the complete source dependency graph.
3. Expand inherited fields before resolving clients, regardless of input order.
4. Validate the complete batch before publishing.
5. Atomically replace the binary bundle generation.

Validation failures leave the previous bundle generation intact.

`terlc interface --check <source.terl>... --out-dir <cache>` derives the same
publications and compares each selected module's interface bytes and complete
validity manifest with the stored entry. Missing, corrupt, or stale entries
produce exit code `1`. Verification neither creates an output directory nor
repairs entries. It checks the supplied modules; unrelated cached modules are
allowed so callers can verify bounded batches in a shared bundle.

Important invariants:

- Interface generation uses formal syntax output, not the AST adapter path.
- Parse errors are reported through the shared diagnostic renderer.
- Output replacement is atomic for the complete interface generation.

## Lifecycle

`run` is invoked once per CLI process execution for the `interface` verb. It
creates the configured export directory on demand and retains no process state.

## Integration Points

- `main.rs`: routes `interface` and supplies `CliState`.
- `terlan_syntax`: parses source into formal syntax output.
- `terlan_hir`: extracts public module interfaces.
- `terlan_storage`: publishes the transactional binary interface bundle.

## Edge Cases

- Missing arguments produce exit code `2`.
- Read, parse, declaration validation, conformance, output-directory, and write
  failures produce exit code `1`.
- Parse diagnostics respect the caller's selected diagnostic format.

## Testing Notes

- Module tests cover invalid dependencies, cross-directory batch boundaries,
  validation before publication, and atomic cache replacement.
