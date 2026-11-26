- [x] Compile focused tests from their transitive import closure rather than the
Focused test interface preparation now indexes source identities without
parsing their bodies, traverses only imports reachable from the selected test,
and prefers explicit `.terli` contracts over sibling implementations. The
deterministic closure algorithm lives in the existing planning boundary: its
complete 14-test crate gate finishes in 0.52 seconds at 195 MiB, and its 795
regions, 50 functions, and 447 lines have exact 100% coverage. Parsing and
interface publication remain thin compiler adapters; directory coverage still
prepares the complete package by design.

