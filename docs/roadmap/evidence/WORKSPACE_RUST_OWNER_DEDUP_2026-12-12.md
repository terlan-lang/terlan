# Complete workspace Rust test ownership

A complete local workspace suite already executes the `validation-union`
library inventory, including changed test modules. Running their focused
selectors first repeats execution even when Cargo reuses the same binary.
The earlier recorded audit found 848 distinct tests selected by 61 early union
owners, with 153.85 seconds of summed focused test durations. That sum is an
observation of duplicated work, not a measured wall-time saving.

The hook now defers those focused union owners to the complete local workspace
suite when that lane is selected, the test profile is `dev`, the suite scope is
empty or `complete`, and neither affected Rust execution nor workspace execution
is delegated. Partial suites, other test profiles, and delegated execution keep
the existing focused checks. PostgreSQL-only tests retain their separate
feature profile in every case. The workspace's inventory, shard coverage,
receipt validation and failure propagation are unchanged.

Validation: the full shell hook regression suite passes. Fixtures verify that
a complete workspace selection avoids the union listing and focused execution,
still runs PostgreSQL tests, and propagates a PostgreSQL failure. Separate cases
preserve focused union execution for partial scopes, delegated workspace or
lane execution, and an alternate test profile. Existing workspace tests retain
shard coverage, bounded concurrency and failure propagation.

Evidence: `target/compiler-push-2026-12-12/workspace-union-owner-dedup-tests.log`.
The original audit is `focused-rust-replay-audit.json` in the same directory.
Full compiler admission and an end-to-end timing comparison remain pending.
This change shifts union failures to their canonical workspace owner; it does
not promise earlier failure reporting for those tests.
