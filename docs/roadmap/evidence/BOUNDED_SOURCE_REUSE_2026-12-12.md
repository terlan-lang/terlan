# Bounded process-local source reuse

DOM compilation repeatedly parsed standard-library sources while linking their
JavaScript implementations. Earlier full admission timed out after 480 seconds
in a shard whose first unfinished test was the browser DOM fixture. Debugger
samples showed interface loading and syntax conversion on that path.

The small independent `terlan-source-cache` crate retains encoded artifacts with
FIFO eviction and explicit entry and byte limits. Formal source parsing uses
256 entries and 16 MiB of retained encoded syntax. SHA-256 identity binds the
full source bytes and path context, including script parsing mode and identity.
Dependency lookup, include expansion, type checking and native planning remain
outside the cache and run with their current inputs. This is process-local reuse,
not persistent warm-command or complete closure-cache compliance.

Producers run outside the cache lock. Failures are not cached. Oversized values
are returned without retention, and encoding is bounded. Publication requires
an exact encoding/decoding round trip; lossy serializers cannot change future
results. Callers receive independently decoded values, preventing mutation of a
returned syntax tree from poisoning later checks.

Validation:

- Seven cache tests cover exact identity, context boundaries, source changes,
  caller mutation, failed producers, disabled/oversized retention, eviction,
  concurrent/nested production, and rejection of lossy serialization.
- All 14 focused compiler tests pass, including the complete DOM execution,
  script identity and source-edit/invalid-input interface regressions.
- Strict cache all-target and compiler-library Clippy pass.
- The compiler suite completed in 155.20 seconds after a 1m53s harness rebuild.

The earlier timeout used the union-feature full-suite owner; this focused run
used native-codegen and a different process load. It proves fixture correctness
in the focused run, not a controlled speedup or the full release latency budget.
The required full candidate run is still pending. Further closure/cache work
remains on the roadmap.

Local evidence in `target/compiler-push-2026-12-12/`:
`source-cache-integration.log`, `source-cache-clippy.log`,
`dom-profile-caller.log`, and `dom-cached-profile.log`.
