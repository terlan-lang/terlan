# Std DB Internals

This directory owns portable database capability contracts for Postgres.

## Responsibilities

- Define source-visible database capability modules.
- Keep target-specific socket, TLS, pooling, and protocol details outside
  Terlan source.
- Preserve typed errors and rows at module boundaries.
- Document which database capabilities are release contracts and which runtime
  adapters remain pending.

## Public Surface

- `std.db.Postgres.Config`: source-visible Postgres connection settings.
- `std.db.Postgres.Pool`: opaque pool handle.
- `std.db.Postgres.Connection`: opaque transaction connection handle.
- `std.db.Postgres.Row`: opaque query row handle.
- `std.db.Postgres.connect`, `query`, `query_one`, `execute`, and
  `transaction`: first small Postgres capability surface.

## Core Model

Postgres is a standard capability, not a core primitive. Terlan source owns
business logic and transaction boundaries. A runtime adapter owns socket I/O,
TLS, pooling, protocol/client library calls, row decoding, and backpressure.

## Verification

Run `make native-boundary-postgres-check` for typed queries, row access,
error handling and resource disposal. Use `make native-boundary-postgres-docker-check`
for live database integration.
