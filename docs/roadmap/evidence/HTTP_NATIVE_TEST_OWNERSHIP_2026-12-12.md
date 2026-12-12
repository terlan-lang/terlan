# Native HTTP fixture ownership

Candidate `459b4ff4bac8ceac514f35a328b6e0449cdaa18e` failed full local
admission. Twelve library shards passed; shard 13 failed the HTTP execution
fixture's 60-second child deadline, and shard 12 exceeded its 480-second
execution deadline. No successful full-admission receipt was produced.

The HTTP fixture compiles and executes native handler images, including a
changed-source reload. It was incorrectly grouped with fast-unit tests. The
same admitted harness and captured environment reproduced the timeout in a
fresh temporary root (60.031 seconds). After the other shards drained, the
unchanged parent fixture passed in another fresh root in 33.717 seconds.
A separate diagnostic child passed in 33.350 seconds; that diagnostic bypassed
the parent watchdog only to collect native phase traces and is not admission
evidence. Native lowering in that trace took milliseconds. These observations
support load sensitivity, not a proved runtime semantic failure.

Move the two native HTTP execution fixtures into the existing serial integration
partition. Keep ordinary dynamic-dispatch fallback tests in the fast partition.
The child deadlines, behavior assertions and complete inventory are unchanged.
A regression proves each native execution has exactly one integration owner
and the fallback retains its library owner. It fails on the previous selectors.

Validation: all 296 orchestrator unit tests and strict all-target Clippy passed.
The unchanged focused HTTP parent fixture passed as described above. Full
admission of the updated candidate remains required.

The independent shard-12 timeout remains open. Its one live serial harness had
completed tests through `commands::doctor::doctor_test::parse_doctor_args_rejects_unknown_option`;
the first uncompleted selection was
`commands::emit_js::js_bindings::tests::browser_dom_fixture_compiles_and_preserves_nullable_host_values`.
The process had consumed over six CPU minutes when inspected. Do not classify
this as fixed by the HTTP ownership change or increase its deadline as a substitute.

Local evidence: `target/compiler-push-2026-12-12/` contains
`candidate-twenty-two-admission.{json,log}`, `http-deadline-focused.{json,log}`,
`http-deadline-repeat.{json,log}` and `http-phase-diagnostic.{json,log}`.
