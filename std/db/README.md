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
- `std.db.Postgres.Row`: opaque, actor-owned query result.
- `std.db.Postgres.decode_row` accepts a list of `TextColumn` values
  from a driver using PostgreSQL text format.
- `std.db.Postgres.connect`, `query`, `query_one`, `execute`, and
  `transaction`: first small Postgres capability surface.

## Core Model

Postgres is a standard capability, not a core primitive. Terlan source owns
business logic and transaction boundaries. A runtime adapter owns socket I/O,
TLS and PostgreSQL protocol calls. A pool has one ordinary connection and
up to 15 concurrent transaction connections. A transaction gets a unique
lease that expires on commit or rollback. The provider exits with the
owning actor. A lost provider can leave the result of a write unknown.
Never retry a mutation solely because the client received an error.

Terlan decodes each column by its PostgreSQL type identifier. Names must be
unique and nonempty. Boolean and integer values are checked at ingestion.
Each JSON read parses a fresh document so edits cannot change later reads.
Other text-format values retain their spelling. A SQL NULL (`None`) fails
a typed read, while JSON `Some("null")` yields a JSON null. Missing names
produce a separate error. Rows cannot be sent to another actor.

## Checking typed SQL

From the compiler checkout, select a trusted offline verifier explicitly.

```sh
compiler/frontend/_build/native/Compile --package --profile --std std \
  --sql-verifier /absolute/path/to/terlan-postgres-verify \
  --sql-schema schema.json src
```

The compiler invokes the verifier with `--analyze` once per SQL expression,
including expressions in unused declarations. It sends SQL with numbered
placeholders, ordered parameter types and the optional schema snapshot over
stdin. SQL literals are visible to the verifier. Interpolated values stay in
the application. A compiler hosted by `RunImage` needs `--allow-process`.

Use a trusted catalog snapshot of at most 1 MiB to check column types and
nullability. Without a snapshot, checks are limited to information available
from the statement and the Terlan types. Offline checking never connects to
the database. With `--profile`, the `phase=sql` line
reports the number of queries checked and elapsed analysis time in nanoseconds.

## Building and running typed SQL

For executable queries, supply the verifier and the expected SHA-256 digest
of a trusted schema snapshot. Obtain the digest from the approved schema
version. The compiler hashes and parses the same bytes.

```sh
compiler/frontend/_build/native/Compile --build --std std \
  --sql-verifier /absolute/path/to/terlan-postgres-verify \
  --sql-schema schema.json --sql-schema-sha256 "$SCHEMA_SHA256" app.bin src
```

The same options work with `--run` and `--session`. A session retains the
verified snapshot, rechecks plans on each revision and only reuses a
program when the source and plans match. Running a saved image or native
executable requires the driver alone.

Use `pool.sql[Item] { SELECT id, title FROM items WHERE id = ${key} }`
for a checked query. Inside a transaction, use the supplied connection
as the receiver to participate in its commit or rollback. The driver
binds parameters in expression order, matches record fields by label and
tuple elements by position, and checks column types even for SQL NULL.
The checked statement determines whether the result contains a list,
an optional row or an affected-row count.

## Running explicit PostgreSQL calls

Build the optional provider with libpq development headers and pkg-config.
Select it by absolute path in a trusted launch environment.

```sh
cc -std=c11 -O2 std/native/libpq/provider.c $(pkg-config --cflags --libs libpq) -o terlan-postgres-provider
export TERLAN_POSTGRES_PROVIDER="$PWD/terlan-postgres-provider"
```

In direct and saved VM runs, pass `--allow-postgres "$TERLAN_POSTGRES_PROVIDER"`.
This grants access to the named executable with fixed arguments and limits.
Native host executables inherit the launch environment. Pass the database URL through `Config`. The provider
receives it on stdin and opens the first connection on demand.

Each request has a 60-second deadline, 1 MiB of framed input and 16 MiB of
combined output. Idle time between requests does not count. The driver sends SQL
and parameters separately. A JSON null binds SQL NULL. Parameterized
operations accept one statement. Use `batch_execute` only with trusted SQL.

## Verification

From the compiler checkout, run the row tests with the self-hosted tools.

```sh
compiler/frontend/_build/native/Compile --test --std std std/db/PostgresRowTest.terl
```

`compiler/test.sh image` also compares direct execution, saved images and
native test binaries. Run `compiler/postgres-test.sh` for direct, replayed
and native execution against a temporary PostgreSQL cluster. It requires
Docker with a locally cached `postgres:18-alpine` image. The default test
uses a Python 3 fixture restricted to the test statements. Pass an absolute
verifier path to exercise the separately installed verifier instead.
