# Native dispatch and package validation on December 13

## Reproduction

The compiler at `b39b26d1d` lowered each ordering test module separately.
The combined application failed with `native_ir.overload_ambiguous`. The
ordinary function and the six implementations of the namesake trait shared
the bare path `std.core.Ordering.compare`. A lambda with no explicit
parameter annotation exposed the collision.

Run these commands from the compiler checkout with a freshly built compiler
and its matching VM and native worker. Separate caches keep the second
command from reusing the first command’s test results.

```bash
cache=$(mktemp -d)
target/debug/terlc --cache-dir "$cache/forward" test \
  std/core/OrderingPropertyTest.terl std/core/OrderingTraitTest.terl
target/debug/terlc --cache-dir "$cache/reverse" test \
  std/core/OrderingTraitTest.terl std/core/OrderingPropertyTest.terl
cargo test --locked --profile dev -p terlan --lib --features validation-union \
  selected_function_keeps_its_body_beside_same_named_trait
```

Both file orders passed all five tests. The regression executes two roots
in one image. It checks a plain import, its use inside a callback, and
bound dispatch to two implementations with distinct return values.
All 979 native IR tests and the phase contract fixtures passed.

## Package selection

[Compiler CI run 49146250644](https://github.com/terlan-lang/terlan/actions/runs/49146250644)
selected only `RunnerTest` for the compilation benchmark. The planner
classified the changed `SuiteTest` as separately owned. All five runner
tests passed but covered only 2 of 21 declarations. The ordinary package
batch now includes both suites even when only the runner source changes.
The joint benchmark passed eight tests and covered 34 of 34 declarations.
The planner passed 94 tests and covered 118 of 118 declarations.

The validation base was `fecd05c2e7136b12a85163da217b695793689af4`.
The revised planner processed all 9,123 paths from `git diff --no-renames
--name-only` between that base and tree `d2c9a0f28914e37389cad3bbf5ae942ef5c4c7ab`.
Its package commands matched the 36 commands executed against that tree
byte for byte, including coverage sources and thresholds. A separate hook
regression checks both runner-only changes and changes including the suite.

| Local run | Result |
| --- | --- |
| Package batches | 36 passed |
| Tests | 772 passed |
| Coverage-enabled batches | 31 |
| Declaration coverage across those batches | 624 of 624 |
| Sum of batch times under concurrent host load | 830.1 seconds |

The package sweep used a fresh shared cache and a single toolchain.
All three executable hashes matched before and after the sweep.

| Binary | SHA-256 |
| --- | --- |
| terlc | `c4ced49b0c2959c46703f573f64e2f057b714fd97e0e02c7c80fcdeeb73efbfc` |
| terlan-vm | `eef622832281e1881cafa8ebbe4e68ec362d401a26c752bf77b77964b08ed6ea` |
| terlan-native-worker | `0f19d67c9fad8946d77e4c620d9f815b906a165fa895b54d3bc4cc35c9c6c4cf` |

The local timing excludes bootstrap and planning. The hosted 900-second
limit and the release-candidate gates require separate evidence.
