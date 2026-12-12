# Standard source syntax reuse

Candidate `8a4867e` extends the bounded syntax cache to file-backed and embedded
standard modules. Syntax keys bind source bytes, path/context, frontend revision
and build policy; interface extraction, provider selection, include expansion
and conformance still use the current graph. Project checks pass their cache
policy explicitly; editor and test helpers without a directory retain process
reuse. The shared store remains limited to 2,048 entries / 64 MiB payloads.

Candidate `ebcea55` also avoids full inheritance resolution for modules whose
expanded syntax contains no struct includes. Macros and shapes still expand,
and imported inclusion still reaches a fixed point. Instrumentation in
`219f8c5` and `bcb4d03` distinguishes source preparation from interface stages.

Validation: 13 interface tests and 14 selected/directory check tests pass.
The interface suite exercises imported inheritance, generated std parents,
transitive atom dependencies and stale/corrupt sidecars. Its edited standard
source test now runs with persistence both disabled and enabled. The CLI build
passes. The initial cache API change failed compilation at unconverted callers;
`8a4867e` explicitly updates those callers rather than adding a legacy wrapper.

Paired local measurement uses 5,489 frozen project/standard files, separate
fresh caches and retained compiler binaries. Every input and compiler hash is
verified before/after. Both cold and warm runs pass:

| Compiler | Cold seconds | Warm seconds | Warm peak RSS KiB |
| --- | ---: | ---: | ---: |
| `bcb4d03` baseline | 8.199 | 7.514 | 231,556 |
| `8a4867e` standard syntax reuse | 9.736 | 5.626 | 215,532 |

Warm interface preparation takes 3,097 ms (required standard modules 2,032 ms,
embedded standard modules 883 ms, contract expansion 102 ms). Source closure
preparation takes 1,483 ms with 212 hits / one miss. This improves the measured
warm check but increases initial cache-population time. It does **not** meet
the five-second warm target or certify release performance on a controlled host.
Earlier observations against live Mario sources are not paired comparisons:
the reachable module count changed from 181 to 213 during concurrent edits.

Reproduction and hashes are retained under `target/compiler-push-2026-12-12/`:
`measure-standard-reuse-pair.py`, `standard-reuse-paired-measurement.json`,
`frozen-backtest-inputs.json`, `frozen-backtest-standard-inputs.json`, and
`paired-*.log` / `paired-*.time`. Focused logs are
`standard-syntax-reuse-tests-callers.log` and
`standard-syntax-reuse-check-tests.log`. Full exact-tree admission remains
pending; these focused results are not a publication receipt.
