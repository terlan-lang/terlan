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

Compiler integration compilation, the new persistent-syntax regression,
application cold/warm measurements and full candidate admission remain pending.
The active full admission of `fecfaebe` predates this change and cannot validate
it. Persistent interface snapshots and directory-check reuse remain separate
requirements; this change does not claim either is complete.
