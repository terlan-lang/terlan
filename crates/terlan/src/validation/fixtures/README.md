The PostgreSQL verifier fixture is `sql-verifier-v1.wasm` from `terlan-postgres`
revision `b04b8f2def72b0cd77bc384a105d256ab41508b6`.

Compiler unit tests execute this package artifact through the production Wasm
host. Dialect implementation and its own tests live in `terlan-postgres`.
The fixture assigns Int to interpolation slots for tests that supply syntax
without inferred types. Consuming-app tests cover actual inferred slot types.
