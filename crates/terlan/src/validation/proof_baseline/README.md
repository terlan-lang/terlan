# CoreIR contract baselines

The CLI tests use these tables to compare phase-contract fixtures with
serialized CoreIR and manifest counters. The tables describe observable
compiler output. They do not certify program behavior.

- `contracts.rs` lists required fragments of the rendered contract.
- `manifests.rs` lists the matching counters.
- `mod.rs` checks the fragments, readiness and numeric fields.
- `proof_baseline_test.rs` checks table consistency and rejection cases.

Keep the structural subset separate from cases requiring a model, including
remote trait dispatch. When changing a fixture, inspect its lowered output,
then update both tables and the associated phase goldens.
