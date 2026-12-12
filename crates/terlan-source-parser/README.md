# Source recognition

This crate joins the shared lexer with `terlan-generated-parser`. Its source, expression, type, and pattern
entry points are all generated from `TERLAN_SYNTAX_SPEC.ebnf`.
The compiler uses this crate for configuration metadata, modules, interfaces,
scripts, and expression, type, and pattern fragments. The production switch is
still under validation. Module-header recognition also uses the generated source
parser on the exact header prefix, after lexing the complete input. Token-output
inspection uses direct lexical projection in `terlan-lexer`, preserving protocol
labels and spans without syntax recognition. The handwritten parser and its test oracle have been removed. Fixed regression
fixtures preserve its verified AST, error, header, and lexical expectations.
Broader compiler/package compatibility validation remains in progress.

The lexer collapses a `Pattern <-` prefix to keep the surrounding grammar LR(1).
After source or expression recognition, this crate recognizes the retained pattern with the
same generated grammar and places its concrete tree into `RefutablePrefix`.
Spans remain offsets into the original source, including for UTF-8 input.
An invalid pattern rejects the enclosing source or expression. There is no alternate parser or recovery
fallback, and semantic lowering does not parse the prefix again.

`terlan-syntax-lowering` consumes these structured trees independently. Keeping
scanner integration and semantic conversion outside the generated-parser crate
allows their changes to reuse generated parser artifacts. The validation crate
loads this source path through its `canonical-program` feature.

`parse_source` recognizes the complete `SyntaxSpec`, including a declaration
prelude and optional executable script body. The shared source automaton receives
the explicit EOF token declared by EBNF, including when invoked by the script-body
facade. Expression, type, and pattern entry points use parser end of input directly. Module/script policy (such as requiring a script body or
rejecting an explicit module header in a script) belongs to semantic lowering.

Expression and script-body fragments disable declaration-only classification
of annotation-schema and configuration headers, so contextual names remain
available in casts. Callable and receiver boundary tokens distinguish shared
prefixes without adding an alternate syntax parser. All declaration contents
are still validated by the generated grammar.

Modules and script bodies share the full-source automaton. Module conversion
rejects executable script tails; the script-body facade rejects declaration
preludes and extracts the authored `ScriptBody` node. Neither path synthesizes
source or invokes a second recognizer.

Interface export declarations are recognized by the shared source grammar.
`terlan-syntax-lowering::lower_interface_module` permits them;
`lower_module` and `lower_script` reject them as interface-only syntax.
Recognition alone is not source-mode acceptance.

Configuration bodies are authored as opaque `ConfigRawBlock` payloads so source
acceptance preserves arbitrary balanced target-specific text. `parse_metadata`
uses an internal `MetadataInput` marker to select `MetadataBlock` in the same
`SyntaxSpec` automaton. The marker cannot be supplied by source text. Structured
metadata and raw payload recognition are both defined in the EBNF; there is no
handwritten metadata parser. The compiler extracts entries when a raw body
belongs to the metadata language and otherwise preserves it as opaque text.
Metadata conversion failures propagate instead of silently discarding entries.

All public parsing functions return `ParseError { message, span }`. Spans use
UTF-8 byte offsets into the original input, including errors inside collapsed
refutable patterns. Messages describe source syntax and hide generated token
numbers and internal entry predicates. Lexer failures retain their own spans;
end-of-input failures point to the end of the supplied fragment.
