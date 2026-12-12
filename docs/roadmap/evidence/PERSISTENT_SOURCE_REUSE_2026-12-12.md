# Persistent source artifact reuse

The selected-file path now opens a disposable `source-artifacts.sqlite3`
database through the separate `terlan-source-cache` crate. Keys bind exact
source bytes and canonical source path to the embedded frontend revision and
build policy. Import selection and interface construction still run against
the current source/root graph; this caches syntax, not conformance decisions.

The caller bounds retention to 2,048 entries and 64 MiB of encoded artifacts;
individual entries are capped at 16 MiB. SQLite transactions publish complete
entries and evict least-recently-used entries. Database growth has an additional
page limit with replacement/index headroom. Checksums bind each payload to its
source/revision key, so a valid payload copied from another key is a miss too.
Checksums and decode limits reject corrupt entries. Storage failures fall back to the original producer,
and parser errors and lossy serialization results are not retained.

With `--timings`, selected source preparation reports discovered/reachable
module counts, disk hits/misses, elapsed time and RSS. A miss can still use the
existing in-process cache; the counters do not claim every miss reparses source.

Validation so far: all 15 source-cache tests and strict all-target Clippy pass.
They cover reopened entries, source/context/revision changes, malformed and
foreign databases, corruption, write failures, eviction, oversize artifacts,
lossy serialization, reentrant producers, independent connections and payload
substitution between source identities.
Logs are in `target/compiler-push-2026-12-12/persistent-source-cache-*`.

Compiler integration: all 14 focused `commands::check` tests pass (4.34 s)
on candidate `4fc611b`, including reopened syntax reuse and rejection of edited
source. The first attempt exposed an invalid unqualified module name in the
new fixture; commit `4fc611b` corrects it. The CLI build also passes.

Mario `BacktestReport.terl` checks succeed with a fresh cache (8.885 s) and a
warm cache (8.557 s). Source preparation discovers 1,253 paths and uses 181
reachable modules: cold 0 hits / 181 misses in 2,823 ms; warm 180 hits / 1 miss
in 882 ms. Maximum RSS is 222,640 / 223,420 KiB. These local observations do
not meet the five-second whole-command warm target. They establish syntax
reuse, not an end-to-end speedup or controlled-host release certification.
Compiler/source SHA-256 identities, commands, logs and timings are recorded in
`target/compiler-push-2026-12-12/persistent-report-check.json`; the source and
compiler hashes remained unchanged across both runs.

Selected checks now also time root resolution, source preparation and interface
graph construction under `--timings`, to locate time outside frontend phases.
The first instrumented run on `219f8c5` succeeds in 8.27 s: root resolution
1 ms, source inputs 868 ms (180 persistent hits), and interface construction
6,429 ms; peak RSS is 222,436 KiB. Interface construction is the measured next
optimization target. The build passes; logs are
`selected-preparation-timings-build.log` and `selected-preparation-profile.log`
in the same evidence directory. This does not isolate individual operations
inside interface construction or certify their reuse/invalidation behavior.
Full candidate admission remains pending. Earlier candidate `fecfaebe` failed
four executable-packaging tests after disk exhaustion; all four passed in
30.29 s after reclaiming inactive artifacts. That focused retry is not a full
admission receipt. Persistent interface snapshots and directory-check reuse
remain separate requirements; neither is claimed complete here.
