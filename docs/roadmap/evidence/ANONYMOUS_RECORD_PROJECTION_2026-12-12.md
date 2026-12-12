# Anonymous record field projection

The compiler emitted allocation descriptors for concrete anonymous records but
omitted them from the registry used by native field projection. As a result,
field reads through a record-returning function or specialized generic identity
failed with `native_ir.field_layout` despite successful typechecking.

The structural type registry now retains the existing anonymous-record allocation
descriptor, including its canonical semantic identity and field types. It recurses
into nested record fields. Field access continues to require the same admitted
identity, field presence, slot and type checks; this does not add a new ABI.

The source execution regressions cover a record-alias constructor with a default
argument, generic identity, scalar and string fields, and nested records.

## Validation

All 72 field-projection, constructor-layout and source-constructor tests pass,
including the two new native object execution regressions. The corrected
record-alias constructor executes, rather than only typechecking or lowering.
Strict compiler-library Clippy with warnings denied, formatting and
diff-whitespace checks pass. Logs:
`anonymous-record-projection-tests.log` and
`anonymous-record-projection-related-tests.log` and
`anonymous-record-projection-clippy.log` under the evidence directory.
Full candidate admission and hosted validation remain required.

## Remaining independent findings

- `({flag: true}).flag` still fails receiver inference with
  `native_ir.field_base`. The change here registers concrete types already
  retained by application lowering; it does not invent a type for that literal.
- A constructor pattern for a record alias is accepted by typechecking but
  rejected with `native_ir.constructor_pattern_identity`. Arbitrary constructor
  functions cannot generally be inverted to recover their input arguments, so
  this needs a consistent pattern contract, not a fabricated nominal layout.

The earlier reduced constructor called itself recursively. Correcting its body
from `Wrapped(value)` to `{value: value}` still reproduces both independent
native errors. The evidence now uses the corrected body.

Reproduction logs are under `target/compiler-push-2026-12-12/`:
`record-projection-corrected-baseline.log`,
`record-pattern-corrected-baseline.log`, and
`direct-record-projection-repro.log`.
