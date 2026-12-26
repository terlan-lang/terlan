# Reusable migration tooling

This crate discovers migration files, validates their markers and names, hashes their contents, and compares them with applied history. It has no compiler or database dependency.

Build with `cargo build -p terlan-migrations`. The executable supports:

```text
terlan-migrations new NAME [directory]
terlan-migrations init [project] --adapter MODULE
terlan-migrations validate [directory]
terlan-migrations status [directory] [--history FILE|-]
terlan-migrations plan [directory] [--history FILE|-]
terlan-migrations snapshot [directory] --capture FILE|- [--output FILE] [--check]
```

The default directory is `db/migrations`. History defaults to an empty array. `--history -` reads JSON from standard input, allowing an adapter to supply history from its active transaction without a temporary file. History may appear before or after the directory.

`new` checks the existing filenames and assigns the later of the current
UTC second and the second after the last migration. It fails if the history
has duplicate versions or the next timestamp cannot be represented. On
Unix it locks the directory during discovery and creation so concurrent
invocations receive distinct versions.

`init` defaults to the current project and requires `terlan.toml`. It creates
`scripts/Migrate.terls` importing `MODULE.run` and asserting the runner's Boolean
result. For PostgreSQL use `--adapter postgres.Commands` after pinning and
fetching a package revision that exports that module. The initializer does not
edit manifests, fetch packages, or overwrite application scripts. The same entry
point works for framework and non-web projects.

Each history row contains `version` (fourteen digits), `name` (snake case), `checksum` (64 lowercase SHA-256 hex digits), and `applied_at` (an RFC 3339 UTC timestamp ending in `Z`). Duplicate versions and malformed rows are rejected.

`plan` writes one JSON object with `schema: "terlan.migration-plan.v1"` and a `pending` array. Each entry contains `version`, `name`, `checksum`, `up_sql`, `up_start_line`, `down_sql`, and `down_start_line`. Down fields are null when absent. The checksum covers the complete source file. SQL and checksum come from the same read.

Missing files, changed names or checksums, and out-of-order history prevent a plan from being emitted. Exit status is 0 on success, 1 for file or history errors, and 2 for invalid arguments. Diagnostics go to standard error.

Database adapters own locking and execution. Acquire the migration lock, read applied history, request a plan with that history, execute its SQL and record its checksums in the same transaction, then commit. Roll back on failure. An exported plan alone does not reserve the database or establish that its history remains current.

Rust adapters can call `pending_migration_inputs` with the complete local input set and history read under their lock. Include previously applied files so the planner can detect changes to their history too. The file-based CLI and the legacy compiler command use this same comparison.

The library also owns the version-one schema snapshot contract in `schema`
and its persistence, drift checks, and migration identity in `snapshot`.
The `terlan.db-schema-snapshot.v1` contract accepts PostgreSQL catalogs. Catalog capture
and database connections remain adapter responsibilities. The compiler uses
the same library to load and verify offline snapshots for SQL analysis.

`snapshot` consumes a `terlan.schema-capture.v1` object containing `catalog`
and `history`. The catalog contains `databaseProduct`, `relations`, and `enums`
using the version-one snapshot field shapes. A provider may include
`providerMetadata` for additional catalog evidence. The tool preserves
that JSON value for the selected verifier and includes it as the third
element of the fingerprint input. When absent, the fingerprint covers
only the ordered relations and enums. Providers must supply stable array
ordering and avoid database-local identifiers. History uses the same rows as
`plan`. The database adapter must capture both while holding its migration lock
and keep that lock until the tool finishes. Pending or mismatched migrations
prevent output. The default destination is `schema.snapshot.json` beside the
migrations directory. `--check` reports corruption or drift without rewriting
the file. Catalog capture and database connections belong to the adapter.
