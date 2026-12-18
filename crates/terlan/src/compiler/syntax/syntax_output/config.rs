use super::*;
use crate::terlan_syntax::span::Span;
use terlan_grammar::tree::{NodeKind, SyntaxNode};
use terlan_grammar::Rule;
pub use terlan_syntax_lowering::{SyntaxConfigEntryOutput, SyntaxConfigValueOutput};

/// Returns whether a preserved raw declaration is a canonical config declaration.
///
/// Inputs:
/// - `kind`: parser-preserved declaration head.
///
/// Output:
/// - `true` when the declaration belongs to the EBNF `ConfigDecl` family.
///
/// Transformation:
/// - Keeps the private parse tree unchanged while allowing syntax output to expose the
///   formal config declaration payload instead of a raw placeholder.
pub(super) fn is_config_declaration_kind(kind: &str) -> bool {
    matches!(kind, "target" | "machine" | "static")
}

/// Extracts the config declaration target from preserved declaration text.
///
/// Inputs:
/// Extracts the config declaration target from preserved declaration text.
///
/// Inputs:
/// - `text`: parser-preserved config declaration text, such as
///   `target vm` or `target js { module: true }`.
///
/// Output:
/// - The first target segment after the config declaration name, or an empty
///   string when preserved declaration text is malformed.
///
/// Transformation:
/// - Reads only the declaration head and leaves the full metadata body in
///   `text`, so later structured metadata parsing can replace this shim without
///   changing consumers that only need the target.
pub(super) fn config_declaration_target(text: &str) -> String {
    text.split_whitespace()
        .nth(1)
        .map(|part| {
            part.trim_matches(|ch: char| matches!(ch, '{' | '}' | '.' | ',' | ';'))
                .to_string()
        })
        .unwrap_or_default()
}

/// Extracts optional structured metadata from an explicitly opaque target body.
/// Both the declaration and metadata recognition use the authored EBNF. A body
/// outside the metadata language remains opaque; conversion errors are fatal.
pub(super) fn parse_config_entries(
    text: &str,
    span: Span,
) -> EbnfCompileResult<Vec<SyntaxConfigEntryOutput>> {
    let tree = terlan_source_parser::parse_source(text).map_err(|error| {
        EbnfCompileError::Parse(
            error.message,
            Span::new(span.start + error.span.start, span.start + error.span.end),
        )
    })?;
    let Some(block) = find(&tree, Rule::ConfigRawBlock) else {
        return Ok(Vec::new());
    };
    // Existing metadata semantics apply to lower-case target identifiers.
    let target = find(&tree, Rule::ConfigIdentifier).expect("config block has a target");
    if text[target.start..target.end]
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_uppercase())
    {
        return Ok(Vec::new());
    }
    let body = &text[block.start..block.end];
    let Ok(metadata) = terlan_source_parser::parse_metadata(body) else {
        return Ok(Vec::new()); // An authored raw body need not be metadata.
    };
    terlan_syntax_lowering::lower_metadata(body, &metadata, |integer| {
        crate::terlan_syntax::integer_literals::parse_integer(integer)
            .map(|value| value.to_string())
            .unwrap_or_else(|| integer.into())
    })
    .map_err(|error| {
        EbnfCompileError::Parse(
            error.message,
            Span::new(
                span.start + block.start + error.start,
                span.start + block.start + error.end,
            ),
        )
    })
}

fn find<'a>(node: &'a SyntaxNode, name: Rule<'_>) -> Option<&'a SyntaxNode> {
    if matches!(node.kind, NodeKind::Rule(rule) if rule == name) {
        return Some(node);
    }
    node.children.iter().find_map(|child| find(child, name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn metadata(source: &str) -> serde_json::Value {
        serde_json::to_value(parse_config_entries(source, Span::new(0, source.len())).unwrap())
            .unwrap()
    }

    #[test]
    fn generated_metadata_preserves_values_and_normalizes_nested_integers() {
        let source = r#"target vm { active: true; mode: fast; count: 0xff; large: 18446744073709551616; ratio: 1.25; text: "a\n"; flags: [false, fast, 0b10,]; options: {nested: {retry: 0o7,},}; }."#;
        assert_eq!(
            metadata(source),
            json!([
                {"key":"active","value":{"kind":"bool","value":true}},
                {"key":"mode","value":{"kind":"symbol","value":"fast"}},
                {"key":"count","value":{"kind":"int","value":"255"}},
                {"key":"large","value":{"kind":"int","value":"18446744073709551616"}},
                {"key":"ratio","value":{"kind":"float","value":"1.25"}},
                {"key":"text","value":{"kind":"string","value":"\"a\\n\""}},
                {"key":"flags","value":{"kind":"list","values":[
                    {"kind":"bool","value":false},{"kind":"symbol","value":"fast"},{"kind":"int","value":"2"}
                ]}},
                {"key":"options","value":{"kind":"map","entries":[
                    {"key":"nested","value":{"kind":"map","entries":[{"key":"retry","value":{"kind":"int","value":"7"}}]}}
                ]}}
            ])
        );
    }

    #[test]
    fn generated_metadata_uses_shared_trivia_and_key_rules() {
        assert_eq!(
            metadata("target vm { // comment\n network . retries: 3; true: false; }."),
            json!([
                {"key":"network.retries","value":{"kind":"int","value":"3"}},
                {"key":"true","value":{"kind":"bool","value":false}}
            ])
        );
    }

    #[test]
    fn opaque_and_blockless_configurations_have_no_metadata() {
        for source in [
            "target vm {}.",
            "target vm.",
            "target vm with adapter.vm.",
            "machine dev.",
            "static cached.",
            "static answer: Int = 42.",
            "target Upper { value: 1 }.",
            "target vm { this is opaque => { nested } }.",
            "target vm { good: 1; broken; }.",
        ] {
            assert_eq!(metadata(source), json!([]), "{source}");
        }
        assert!(parse_config_entries("target vm {", Span::new(10, 21)).is_err());
    }
}
