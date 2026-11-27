Status date: 2026-11-27
- [x] Compile focused tests from their transitive import closure rather than the
Focused test interface preparation now indexes source identities without
parsing their bodies, traverses only imports reachable from the selected test,
and prefers explicit `.terli` contracts over sibling implementations. The
deterministic closure algorithm lives in the existing planning boundary: its
complete 14-test crate gate finishes in 0.52 seconds at 195 MiB, and its 795
regions, 50 functions, and 447 lines have exact 100% coverage. Parsing and
interface publication remain thin compiler adapters; directory coverage still
prepares the complete package by design.

- [x] Add `Int.checked_mul_div` with widened, overflow-safe intermediate
`Int.checked_mul_div` now computes through a signed 128-bit native intermediate,
truncates division toward zero, and returns `None` for zero divisors or final
results outside `Int`. Native ABI, Core intrinsic, bootstrap/direct JavaScript,
and 100% standard-library declaration coverage exercise signed, truncating,
widened, zero-divisor, and boundary-overflow cases.

