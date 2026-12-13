# Session replay runtime validation for 0.0.11

## Scope

The December 13 session-close workload retains admitted session plans while
reading an identified CSV cursor. All market bars drive execution and accounting.
Only regular-session closes update the moving average. The old bar-level run
cannot substitute for this workload.

The compiler and worker were frozen at `86c0b7685`. The updated release VM
matches production sources through `01b5f7e9f`. The following tests isolate
the runtime changes before measuring the application.

| Commit | Check | Result |
| --- | --- | --- |
| `44b95d134` | Cancel a blocked shard and an active image with a native helper | No surviving children after SIGINT or SIGTERM |
| `18da1ed8a` | Complete 28 capabilities, then repeatedly yield with a diagnostic limit of 64 | First yield counted as 1, uninterrupted work still failed at 65 |
| `91c8738ee` | Prepend to persistent tail views and compare lists of different lengths | Original list and views preserved, allocation bounded to a tree path |
| `540e6b978` | Compact shared edges and duplicate roots with an exact work budget | One destination per object, short budget rejected before mutation |
| `01b5f7e9f` | Configure per-actor heap limits | Collection work follows the configured hard limit, default remains 128 MiB |

## Measurements

The original 900-second run timed out. The separate extended run stopped
at 22m09.61s on continuation 1,048,577 with `pure_native_resume_budget`.
After interval and collection changes, the default 64 MiB actor heap
encountered `tvm.managed.collection_budget` after 5m23.13s. Both failures
preceded final reporting.

For the next diagnostic, the process received
`TERLAN_VM_MANAGED_HARD_HEAP_BYTES=268435456`. This is a per-actor payload
limit. Host metadata, helper memory and copying space also consume RAM.
The direct VM completed in 21m02.98s with 1,439,676 KiB peak RSS. A second,
profiled execution produced the same output byte for byte. The runtime
suite passed 2,470 tests with five ignored. The application passed 41
session tests and five additional tests covering 50 of 50 declarations.

## Packaged result

A parallel execution of the same packaged runner passed the full economic
verifier. The input manifest matched the isolated runner exactly. All execution
hashes were checked again, and the result matched both direct VM runs byte for
byte. The packaged run took 29m36.61s with 1,439,660 KiB peak RSS under a
3,600-second diagnostic timeout. Its managed hard heap was 256 MiB.

A second packaged replay of the same frozen build finished in 43m35.77s
with 1,433,496 KiB peak RSS. The same 256 MiB heap and 3,600-second
diagnostic timeout applied. The verifier and all four execution checksums
passed. The two results are byte-identical. Other builds ran concurrently,
so neither timing is a controlled comparison. The frozen manifest predates
the application change that binds the heap setting to the execution receipt.

| Artifact | SHA-256 |
| --- | --- |
| Release VM | `39853e37656a9b0c97a3e723b4ac7f163e89f5c33b4d0ac5e9da1491c6a7826b` |
| Runner | `c12c4c8bdd001662d420a89142b2a604bd8353cd637bf2b7138e8e3b2252c89e` |
| Result | `ea8f323288863a6bc9e723fec9f5ea833ccbcc1732a8879d45dc6b86abedb463` |

The runner occupies 38,500,843 bytes. Its incremental build with the changed
VM took 15.16s and peaked at 567,612 KiB. The previous cold runner build took
10m21.71s and peaked at 4,695,232 KiB. The 900-second execution target
remains open. Release publication requires a single admitted revision and
all other roadmap gates.

## Optimization experiment

A package-specific Rust optimization level of 3 produced a 28,738,528-byte
VM, down from 32,905,448 bytes. The two attempts to build the full package
both timed out in the 900-second moving-average admission test. A separate
direct run of the previously verified image with the experimental VM and
256 MiB managed heap also timed out at 900 seconds with exit 124. The
launcher reaped its shard on SIGTERM. Host contention affected this run,
which consumed 539.13 seconds of user CPU time. No production profile change
or speedup claim follows from these measurements.
