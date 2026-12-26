# Typed SQL forms

Terlan owns the syntax of `sql[Row] { ... }`, interpolation binding, Terlan
types and CoreIR. The application's pinned driver package owns SQL dialect
analysis. PostgreSQL is the current supported target.

## From source to a typed query

1. [SQL regions](../../syntax/sql_regions.rs) and [binding](../sql_forms.rs)
   identify interpolation expressions outside quoted text and comments.
   Binding replaces each expression with a positional parameter in order.
   User-written positional placeholders and empty interpolations are errors.
2. [Expression checking](../expression/sql.rs) checks the Terlan expressions
   and passes their ordered scalar types and any schema snapshot to the
   selected [package verifier](../../../validation/sql_verifier.rs).
   Set `build.sql_verifier` to a direct, pinned Git dependency. The loader
   obtains its locked `sql-verifier-v1.wasm` and runs `sql_analyze` with
   memory and execution limits. A module without SQL loads no verifier.
3. The package returns a statement shape or a diagnostic. The shape carries
   [operation class and transaction requirement](classification.rs),
   cardinality, optional projected names and optional [resolved schema
   columns](database.rs). Expression checking compares these with the declared
   Terlan row. Unknown projection metadata does not establish schema compatibility.
4. [Wrapper planning](../sql_forms.rs) retrieves the checked statement.
   The compiler checks row type arity and parameter count, rejects ambiguous
   cardinality and leaves transaction control to the typed transaction API.
   Production compilation fails if the checked shape is missing.
5. [Core lowering](../core_sql_lowering.rs) preserves the bound SQL, expression
   parameters, query kind, transaction requirement, projection names and
   result type in `CoreExpr::SqlQuery`.

| Package cardinality | Terlan result |
| --- | --- |
| `optional_one` | `Result[Option[Row], Error]` |
| `many_rows` | `Result[List[Row], Error]` |
| `affected_rows` | `Result[Int, Error]` |
| `ambiguous` | No wrapper |

## Recoverable execution errors

The native SQL capability returns an `Error` with a stable atom in `code`.
The image includes these atoms whenever it contains a typed SQL expression,
even when the caller only handles `Err(reason)` generically.

| Code | Meaning |
| --- | --- |
| `transaction_required` | The package requires transaction control that the standalone SQL expression cannot provide. The statement has not run. |
| `database_unavailable` | The VM could not initialize its database client. |
| `query_failed` | The client failed to execute the statement. This includes errors opening a pooled connection on first use. |

Use the code for branching and the message for diagnostics. A transaction
requirement applies even when only a nested query takes a row lock.

## Verification

The [compiler tests](../sql_forms_test.rs) can load a PostgreSQL verifier
fixture under `cfg(test)`. Exercise driver classification and snapshot
diagnostics in the driver's own verifier tests. Also check a consuming
application with the real compiler to cover dependency selection, missing
registration and source locations. Turlo's `make test-postgres-verifier`
generates such an application from the adjacent PostgreSQL checkout.
