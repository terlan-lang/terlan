# Imported singleton parameter defaults

`context: Option[Int] = None` was rejected as nonconstant even though normal
expression inference resolved the imported singleton correctly. The default
validator now supplies those same resolved atom values to constant evaluation.
It visits names used in the default rather than scanning all visible aliases.
Signatures without defaults do not allocate a parameter-name set.

Runtime parameters shadow aliases, including later parameters in the same
signature. Opaque, generic, nonsingleton and unknown names remain invalid;
function calls remain subject to the existing constant-evaluation restrictions.
The ordinary expected-type check still rejects an atom default for an Int.

Validation:

- Seven new Rust regressions passed: standard Option.None, renamed imports,
  local and aggregate values, constructors, parameter shadowing in both orders,
  invalid defaults, incompatible types, and canonical atom materialization.
- Existing focused checks passed: 38 argument/constructor tests, one adversarial
  parameter-reference test, eight imported-atom tests, and seven value-lifecycle
  tests. The imported-atom group includes the new materialization regression.
- Compiler library Clippy passed with warnings denied under native-codegen.
- The rebuilt compiler accepts the original reduced source check.
- `tests/language/ImportedSingletonDefaultTest.terl` passes four execution tests
  and 7/7 declaration coverage: omitted default, explicit override, aggregate
  defaults, and a nominal struct constructor. The measured warm run took
  2.66 seconds; it does not establish the general release budget.

Reproduce the execution gate:

```sh
terlc test tests/language/ImportedSingletonDefaultTest.terl \
  --coverage --coverage-source tests/language/ImportedSingletonDefaultTest.terl \
  --coverage-threshold 100
```

Logs are retained under `target/compiler-push-2026-12-12/` with the
`singleton-default-` prefix. Full candidate admission remains pending.

## Independent checked/native disagreement

This reduced case contains no imported atoms and uses a literal default:

```terlan
module tests.language.ConstructorRecordPatternTest.
type Wrapped = {value: Int}.
constructor Wrapped { (value: Int = 0): Wrapped -> {value: value} }.
@test
pub record_pattern(): Bool ->
    case Wrapped() { Wrapped(0) -> true; _ -> false }.
```

Native lowering rejects `Wrapped/1` with
`native_ir.constructor_pattern_identity` after typechecking accepts the source.
A related projection through this record-alias constructor also failed with
`native_ir.field_layout`. The singleton-default execution regression uses a nominal struct and does not
claim to resolve these independent disagreements.
The original fixture called its constructor recursively; the corrected body above
returns the record directly. The corrected pattern and projection still fail
independently, as recorded in `record-pattern-corrected-baseline.log` and
`record-projection-corrected-baseline.log`. See the subsequent
[anonymous record projection evidence](ANONYMOUS_RECORD_PROJECTION_2026-12-12.md)
for the projection fix and remaining limits.
