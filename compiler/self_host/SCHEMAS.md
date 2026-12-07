# Self-Hosted Compiler Schemas

The self-hosted compiler communicates with Rust bootstrap and backend
components only through versioned canonical documents. Private Rust syntax,
HIR, type-checker, Cranelift, and VM structures are not schema fields.

## `terlan.self-host.tokens.v1`

Contains ordered tokens with lexical kind, exact lexeme, and half-open UTF-8
byte plus one-based line/column spans. Comments and whitespace are trivia and
are not emitted. Invalid source characters produce lexical diagnostics rather
than replacement tokens.

## `terlan.self-host.interface.v1`

Contains module identity, imports in source order, and public declaration
kind/name rows. It is intentionally narrower than the future typed public API
manifest.

## `terlan.self-host.source-evidence.v1`

Binds the source name and SHA-256 digest to token and interface documents,
acceptance status, and typed lexical/interface diagnostics. This is the first
differential envelope consumed by stage-0 and stage-1 comparisons.

## `terlan.self-host.analysis-resources-observation/v1`

Contains exactly seven ordered `metric, used, limit` rows. Both numeric fields
are unsigned decimal integers and every metric must occur exactly once:

- `modules`: non-comment source-closure entries.
- `tokens`: non-empty canonical token-evidence records, excluding schema rows.
- `syntax-nodes`: non-empty canonical syntax-evidence records, excluding schema
  rows.
- `type-constraints`: non-empty common and supplemental semantic-evidence
  records, excluding schema rows.
- `core-instructions`: typed actor-Core JSON objects carrying an `opcode`.
- `actor-continuations`: actor-IR JSON objects carrying a
  `continuation_identity`.
- `native-bytes`: byte length of the converged Stage 2 actor-aware application
  object.

The limits come from `phase/ANALYSIS_RESOURCE_LIMITS.tsv`. Missing, duplicate,
signed, reordered, or additional rows are invalid. The Terlan hardening tool
publishes authority evidence only when every measured value is within its
checked-in limit.

## `terlan.self-host.production-evidence-plan/v2`

Defines every artifact comparison required before promotion. A `parity` row
names a gate, canonical reference, canonical candidate, and last-written
marker. An `identity` row names an artifact and its digest output. Duplicate
keys, missing inputs, failed comparisons, and unknown row kinds fail closed.

## `terlan.self-host.production-authority-sources/v2`

Defines the complete ordered catalog consumed by the final authority decision.
Gate rows name a marker and its required state. Identity rows name persisted
digest evidence. The catalog is complete only when every Phase 4 through Phase
9 requirement represented by the production decision has exactly one row.

## `terlan.self-host.production-authority/v2`

The strict two-column catalog produced from the authority-source contract.
Every gate row must equal `pass`; identity rows must contain canonical SHA-256
identities. The Terlan projector rejects unknown, malformed, duplicate, or
missing rows and retains `terlc0` whenever projection or evaluation fails.

## Evolution rules

- Schema names and versions are explicit fields.
- Existing field meaning cannot change within one version.
- Additive optional evidence requires a documented default.
- Removed, renamed, reordered-semantic, or reinterpreted fields require a new
  schema version.
- Reports from different source revisions cannot form one bootstrap candidate.
- Native object bytes are not a substitute for canonical semantic evidence.
