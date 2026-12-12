# Import-closure preparation for selected source checks

Candidate `117c85ee` accepts an explicitly selected constant-returning function
alone, but rejects it when an unimported sibling or unused declared dependency
contains invalid syntax. The selected source is unchanged and imports neither.
Baseline fixtures, compiler identity and output are retained under
`target/compiler-push-2026-12-12/focused-check-unreachable-baseline/`.

Project-owned file checks now index source paths with the existing
`SourceModuleIndex`, parse selected files, and follow their transitive imports
to prepare interfaces. Directory checking retains its full-root scope. Package
resolution still validates the declared dependency graph; this change does not
claim lazy package-manifest resolution or persistent cross-command reuse.

Validation:

- Rust checking passes for the compiler library and test targets with
  `validation-union`.
- All 13 `commands::check` tests pass in 2.71s. They include a script consuming
  a project module beside an invalid unused source, transitive dependency
  selection, rejection of a malformed reachable dependency, batch selection
  and ordinary directory cache publication.
- Formatting and whitespace checks pass.
- Strict compiler-library Clippy passes with `validation-union`; log:
  `selected-source-closure-lib-clippy.log` in the same evidence directory.

Logs: `target/compiler-push-2026-12-12/selected-source-closure-{check,tests}.log`.
The focused test binary build took 5m07s in an isolated cache; test execution
timing is not a compiler build or application source-check benchmark. The
application cold/warm timing gates and full candidate admission remain open.

A broader strict Clippy invocation including test targets failed with 110 lint
errors in 65 source files, all byte-identical to this change's parent revision.
None of its diagnostic paths belongs to the edited files. This is recorded as
an outstanding test-lint finding, not a passing check or a reason to suppress
lints. Details: `selected-source-closure-clippy.log` and
`selected-source-clippy-diagnostics.json` in the same evidence directory.
