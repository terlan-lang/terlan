# Terlan Target Inference

Terlan target selection is derived from typed compiler evidence. A source file
does not need a target flag when its resolved imports, checked annotations, and
required runtime capabilities identify the runtime family.

The inference rule is:

1. Target-neutral code defaults to `vm`.
2. `std.vm.*`, `std.native.*`, `std.http.*`, and `std.db.*` evidence requires
   `vm`.
3. `std.js.*` evidence requires the narrowest JavaScript profile:
   `js.shared`, `js.browser`, or `js.worker`.
4. Mixed runtime families are compile-time conflicts.
5. Without an explicit target, typed evidence selects the backend. An explicit
   `build` target selects the backend first; that backend then validates only
   its reachable closure. This permits one project to own separate VM and
   browser roots without unrelated evidence vetoing either artifact.

Future Wasm, WASI, mobile, embedded, and native targets must extend this model
with typed evidence. They must not reintroduce source-location heuristics or
profile guessing that is disconnected from the typechecked program.
