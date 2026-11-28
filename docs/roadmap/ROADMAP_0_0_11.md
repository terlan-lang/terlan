Status date: 2026-11-28
- [x] Compile focused tests from their transitive import closure rather than the
- [x] Compile pre-commit compiler binaries, Clippy, and affected Rust tests
  under the single `validation-union` feature graph so Cargo reuses one
  library and test harness instead of rebuilding incompatible feature sets.
Focused test interface preparation now indexes source identities without
parsing their bodies, traverses only imports reachable from the selected test,
and prefers explicit `.terli` contracts over sibling implementations. The
deterministic closure algorithm lives in the existing planning boundary: its
complete 14-test crate gate finishes in 0.52 seconds at 195 MiB, and its 795
regions, 50 functions, and 447 lines have exact 100% coverage. Parsing and
interface publication remain thin compiler adapters; directory coverage still
prepares the complete package by design.

- [x] Add `Int.checked_mul_div` with widened, overflow-safe intermediate
- [x] Make a type import admit its provider's receiver and static operation
  namespace while keeping unqualified calls behind explicit function imports
  and constructors behind explicit value imports.
- [x] Include type-only imports and transitively imported non-test support
  modules in focused test compilation without adding test roots to package
  coverage ownership.
`Int.checked_mul_div` now computes through a signed 128-bit native intermediate,
truncates division toward zero, and returns `None` for zero divisors or final
results outside `Int`. Native ABI, Core intrinsic, bootstrap/direct JavaScript,
and 100% standard-library declaration coverage exercise signed, truncating,
widened, zero-divisor, and boundary-overflow cases.

Type import resolution now binds the local type name to its defining module,
including selected aliases, so both receiver calls and `Type.operation(...)`
calls share one import contract. Focused test context derives the active test
source root from its declared module identity and traverses type-only and
ordinary imports from that root. Domain-neutral positive, negative, provider-
retention, closure, and executable support-module regressions cover the
contract.

The compiler hook now applies the existing `validation-union` feature alias to
its staged binaries, Clippy, and every focused `terlan` Rust-test lane. Hook
contract tests reject regression to separate default or `quality-tools` build
graphs.

