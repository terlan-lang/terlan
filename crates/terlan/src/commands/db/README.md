# DB command compatibility layer

The compiler retains `terlc db` argument parsing, offline migration commands,
database URL validation, and scoped development dependencies. Migration
discovery, checksums, status comparison, and snapshot persistence come from
`terlan-migrations`. Live database operations belong to the application's
selected package. There is no built-in PostgreSQL migration executor, history
reader, or catalog-capture fallback.

## Migration from the built-in adapter

Pin and fetch a revision of `terlan-postgres` that exports `postgres.Commands`,
then run this command in the Terlan project:

```sh
terlan-migrations init --adapter postgres.Commands
```

This creates `scripts/Migrate.terls` without replacing an existing script.
Create migrations with `terlan-migrations new NAME`, set
`TERLAN_DATABASE_URL`, and keep using `terlc db migrate`, `status`,
`snapshot`, `rebuild`, or `reset`. The same setup works for non-web libraries
and Turlo applications. Custom scripts can call package APIs directly.

A live command without a project adapter fails with
`error[db.migration.adapter_missing]` and setup instructions. Adapter selection
happens before starting Compose dependencies or opening a database connection.
Offline `init`, `new`, `validate`, and `status` without a database URL
remain available without a package adapter. Compiler `db init` creates the
migration directory; standalone `terlan-migrations init --adapter MODULE`
creates the application script.

## Application protocol

Discovery stops at the nearest ancestor containing `terlan.toml`. The compiler
runs its `scripts/Migrate.terls` from that project root using the current
compiler executable. The first two arguments are action (`apply` for
`migrate`) and absolute migration directory. For ordinary migration commands
the remaining arguments are development and confirmation Booleans. For
`snapshot` they are the absolute output path and check Boolean. Relative output
paths are resolved against the caller's directory before changing directories.

`TERLAN_DATABASE_URL` carries the URL; `TERLAN_MIGRATIONS` selects the
standalone tool. A relative tool path containing directory components is
resolved against the caller's working directory. An adapter's failure is
returned to the caller without executing another provider.

Destructive commands still require both `--dev` and `--confirm`, an explicit
loopback host, and an unprotected development connection. These guards run before
adapter dispatch. The package independently enforces its development target
policy. Project-owned Compose dependencies start only for local targets;
cleanup is scoped to dependencies started by this command.

## Ownership

- `args`: parses the compatibility command surface.
- `application_adapter`: selects and invokes the required project runner.
- `database_config`: resolves URLs and enforces development safeguards.
- `migration`: re-exports the shared migration library.
- `snapshot`: supplies the shared default destination and snapshot regression tests.
- `postgres.Commands` and `postgres.Migrations` in the pinned package own live
  command dispatch, locking, history, execution, and guarded rebuilds.
- `postgres.Snapshots` owns PostgreSQL catalog capture.
- `terlan-migrations snapshot` validates captured history and writes or checks
  the version-one snapshot contract.

The package acquires a nonblocking transaction advisory lock, reads history
under that lock, requests a plan, and applies all pending SQL batches and history
inserts in one transaction. Failures roll back pending changes. The shared tool
rejects duplicate IDs, missing local files, renamed migrations, changed
checksums, and out-of-order history.

Migration files use `YYYYMMDDHHMMSS_name.sql`, a required `-- +terlan Up`
section, and an optional following `-- +terlan Down` section. Checksums cover
the complete source file. Discovery is shallow, and duplicate/unknown markers
or empty Up sections fail validation.

Snapshots default to `db/schema.snapshot.json`. `--output` selects another
path and `--check` preserves the file. The package requires applied, matching
migrations before capture. Shared checks distinguish unmanaged schema changes
(`db.schema.dirty`), stale migration identity (`db.snapshot.drift`),
corruption (`db.snapshot.corrupt`), and unsupported format or product
(`db.snapshot.unsupported_contract`). The file contains no connection URL.

## Verification

Pure tests cover shared parsing/status behavior, snapshot integrity, CLI
arguments, adapter discovery, and development guards. The live lifecycle builds
a non-web project pinned to the PostgreSQL command package and invokes the
actual compiler executable. It verifies contention, rollback, lock release,
schema drift, replay fingerprints, and typed SQL against the resulting snapshot.

Build `terlc` and `terlan-migrations` before running the live test. Set
`TERLC` to test another compiler executable. The test seeds its immutable Git
cache from an adjacent PostgreSQL checkout when available, otherwise package
fetch must resolve the pinned revision. Unpublished revisions require the local
checkout or an existing cache.

`make vm-db-migration-command-check` runs the live lifecycle and validates
redacted version-two evidence identifying the required package revision. The
quality check rejects a restored built-in command executor and precedes SQL
validation. The native PostgreSQL transport remains separately tested.
