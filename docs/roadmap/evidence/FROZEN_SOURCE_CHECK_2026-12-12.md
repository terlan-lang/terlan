# Frozen source-check measurement, 2026-12-12

Compiler candidate: `0497b139582bb6a5cf247e67e4e9474440cb36cf`.
Tree: `03c31adcf0af5f05d892801b48219cfefa8f69b3`.
Compiler binary SHA-256: `ebc988953942f0fc87d205c8f9554de31cbc1d8696ed5259705ce30cde079e5b`.

The selected source is `trading-backtest/src/trading/backtest/BacktestReport.terl`.
The frozen input set contains 5,489 project and standard-library files; the
ordered manifest identity is `0c1b1f000df00ead37ea153b11ba0174e47732f6c4642a3b52c4fafe93c8858f`.
All input hashes and the retained compiler hash were checked before and after
measurement. The compiler binary is retained by hardlink so subsequent builds
cannot replace the measured artifact.

One fresh compiler-cache run was followed by three runs using that cache.
Each invocation ran `terlc --timings --cache-dir <cache> check <source>` under
`/usr/bin/time -v`. Cold here means an empty compiler cache, not a flushed OS
page cache. Durations include process startup and exit.

| Run | Wall seconds | Peak RSS (KiB) | Exit |
| --- | ---: | ---: | ---: |
| cold | 9.494 | 232348 | 0 |
| warm-1 | 3.691 | 215016 | 0 |
| warm-2 | 3.719 | 215528 | 0 |
| warm-3 | 3.681 | 215724 | 0 |

All three warm observations fall below the five-second source-check target.
These local runs overlapped full candidate admission; they do not certify
controlled-host release performance. The prior standard-reuse observation was
9.736 seconds cold and 5.626 seconds warm. Different candidate changes and host
activity prevent attributing the difference solely to the recency index.
Full compiler admission and the remaining release gates are still required.

Reproduction materials are retained under
`target/compiler-push-2026-12-12/`: `measure-candidate52-source-check.py`,
`candidate-fifty-two-source-measurement.json`,
`candidate-fifty-two-compiler-identity.json`, both frozen input manifests,
and the four `candidate-fifty-two-source-*.log` and `*.time` files. The script
requires a fresh cache path; preserve the recorded cache and artifacts when
preparing another run. Frozen project sources are local evidence, not embedded
in this report.
