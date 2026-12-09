# Self-hosted agent reference

The semantic development image can resolve a local binding and prepare a
checked rename candidate. It uses the self-hosted frontend, lexical resolver,
and semantic checker in Terlan. The command accepts a source module and a
newline-delimited manifest of its imported interface artifacts. Generate those
artifacts with the same image's `interface-unit` command. An empty manifest
works for a module with no imports.

Build the image using an existing `terlc` from the repository root.

```sh
work=$(mktemp -d)
bash compiler/self_host/scripts/agent_reference_image.sh target/debug/terlc "$work/image"
image="$work/image/bin/terlan-self-host"
: > "$work/interfaces.manifest"
source=compiler/self_host/corpus/semantic/Bindings.terl
```

Query the reference at UTF-8 byte offset 150. The response identifies the
binding declaration and resolved reference offsets and includes a snapshot
identity for the source and its loaded interfaces.

```sh
query=$("$image" agent-query "$source" "$work/interfaces.manifest" 150)
printf '%s\n' "$query"
snapshot=$(printf '%s\n' "$query" | jq -r '.snapshot')
"$image" agent-rename "$source" "$work/interfaces.manifest" 150 "$snapshot" subtotal
```

The rename accepts a fresh lowercase identifier for a simple local `let` binding.
It rewrites the selected declaration and references by source span, checks
the candidate with the same compiler, and checks that the renamed binding
resolves with the expected number of references. A successful response contains
the candidate source and its SHA-256 digest on stdout for review.

This is a scoped reference for semantic query and candidate verification. The
[M2 transaction milestone](../../docs/roadmap/ROADMAP_LLM_NATIVE_COMPILER.md#m2-verified-semantic-rename-transactions)
tracks isolated preparation, workspace-wide rename, and verified publication.
