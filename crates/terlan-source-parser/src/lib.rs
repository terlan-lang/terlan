//! Source recognition through the generated EBNF parser, including structured
//! lexical islands. There is no dependency on the handwritten parser.
use std::sync::LazyLock;
use terlan_generated_parser::{
    canonical_program::SyntaxSpecParser,
    scanner_tokens::{Token, LEXICAL_RULES, TERMINALS},
};
use terlan_grammar::tree::{NodeKind, SyntaxNode};
use terlan_grammar::Rule;
use terlan_lexer::ebnf_projection::{project_with_rules, LexicalRules, ProjectionError};

mod diagnostics;
mod fragments;
pub use diagnostics::ParseError;
type Result<T> = std::result::Result<T, ParseError>;
type ParserToken = std::result::Result<(usize, Token, usize), String>;

// The generated ABI lists terminals in lexical order. Lexical rules are
// grammar-wide, while declaration predicates depend on the entry point.
fn terminal(name: &str) -> Option<Token> {
    TERMINALS
        .binary_search_by_key(&name, |(label, _)| *label)
        .ok()
        .map(|index| TERMINALS[index].1)
}

static RULES: LazyLock<std::result::Result<LexicalRules<'static>, ProjectionError>> =
    LazyLock::new(|| {
        LexicalRules::compile(LEXICAL_RULES.iter().map(|(pattern, token)| {
            let name = TERMINALS
                .iter()
                .find(|(_, candidate)| candidate == token)
                .expect("generated lexical terminal")
                .0;
            (name, *pattern)
        }))
    });

fn tokens(source: &str, offset: usize, declarations: bool) -> Result<Vec<ParserToken>> {
    let diagnostic = |error: ProjectionError| {
        ParseError::new(
            error.message,
            offset + error.span.start,
            offset + error.span.end,
        )
    };
    let rules = RULES.as_ref().map_err(|error| diagnostic(error.clone()))?;
    let projected = project_with_rules(source, rules, |name| {
        (declarations
            || !matches!(
                name,
                "@predicate:annotation keyword introducing a schema declaration"
                    | "@predicate:start of a configuration declaration"
            ))
            && terminal(name).is_some()
    })
    .map_err(diagnostic)?;
    projected
        .into_iter()
        .map(|token| {
            let value = terminal(&token.terminal).ok_or_else(|| {
                ParseError::new(
                    "unsupported token",
                    token.start + offset,
                    token.end + offset,
                )
            })?;
            Ok(Ok((token.start + offset, value, token.end + offset)))
        })
        .collect()
}

/// Recognizes a pattern using the same authored EBNF as complete modules.
pub fn parse_pattern(source: &str) -> Result<SyntaxNode> {
    fragments::parse(tokens(source, 0, false)?, fragments::Entry::Pattern)
        .map_err(|error| diagnostics::generated(error, source.len()))
}

/// Recognizes complete source, including a declaration prelude and script body.
/// Module/script policy and AST construction are subsequent semantic steps.
pub fn parse_source(source: &str) -> Result<SyntaxNode> {
    parse_source_with_context(source, true)
}

fn parse_source_with_context(source: &str, declarations: bool) -> Result<SyntaxNode> {
    parse_source_mode(source, declarations, None)
}

/// Parses metadata using an internal EBNF entry marker, never source text.
/// The same generated automaton recognizes source and metadata fragments.
pub fn parse_metadata(source: &str) -> Result<SyntaxNode> {
    let tree = parse_source_mode(
        source,
        false,
        Some("@predicate:internal entry marker for configuration metadata"),
    )?;
    tree.children
        .into_iter()
        .find(|node| node.kind == NodeKind::Rule(Rule::MetadataBlock))
        .ok_or_else(|| ParseError::new("metadata entry has no metadata block", 0, source.len()))
}

fn parse_source_mode(source: &str, declarations: bool, marker: Option<&str>) -> Result<SyntaxNode> {
    let mut input = tokens(source, 0, declarations)?;
    if let Some(marker) = marker {
        let token = terminal(marker).ok_or_else(|| {
            ParseError::new(
                "generated parser has no requested entry marker",
                0,
                source.len(),
            )
        })?;
        input.insert(0, Ok((0, token, 0)));
    }
    let eof = terminal("@predicate:end of input after optional whitespace and comments")
        .ok_or_else(|| {
            ParseError::new(
                "generated source parser has no EOF terminal",
                0,
                source.len(),
            )
        })?;
    let last_token_end = input
        .last()
        .and_then(|token| token.as_ref().ok())
        .map_or(0, |(_, _, end)| *end);
    input.push(Ok((source.len(), eof, source.len())));
    let mut tree = SyntaxSpecParser::new().parse(input).map_err(|error| {
        diagnostics::with_source_context(
            source,
            if marker.is_none() {
                diagnostics::source(error, source.len(), last_token_end)
            } else {
                diagnostics::generated(error, source.len())
            },
        )
    })?;
    expand_patterns(source, &mut tree)?;
    Ok(tree)
}

/// Recognizes an expression fragment without declaration-only contextual words.
pub fn parse_expression(source: &str) -> Result<SyntaxNode> {
    let mut tree = fragments::parse(tokens(source, 0, false)?, fragments::Entry::Expression)
        .map_err(|error| {
            diagnostics::with_source_context(source, diagnostics::expression(error, source.len()))
        })?;
    expand_patterns(source, &mut tree)?;
    Ok(tree)
}

/// Recognizes a type fragment using the same authored grammar as complete source.
pub fn parse_type(source: &str) -> Result<SyntaxNode> {
    fragments::parse(tokens(source, 0, false)?, fragments::Entry::Type)
        .map_err(|error| diagnostics::generated(error, source.len()))
}

/// Recognizes the executable part of a script, including implicit bindings.
pub fn parse_script_body(source: &str) -> Result<SyntaxNode> {
    let tree = parse_source_with_context(source, false)?;
    let sequence = tree
        .children
        .into_iter()
        .find(|node| node.kind == NodeKind::Rule(Rule::SourceSequence))
        .ok_or_else(|| ParseError::new("source has no source sequence", 0, source.len()))?;
    if sequence
        .children
        .iter()
        .any(|node| node.kind == NodeKind::Rule(Rule::Declaration))
    {
        return Err(ParseError::new(
            "script-body fragment cannot contain declarations",
            sequence.start,
            sequence.end,
        ));
    }
    sequence
        .children
        .into_iter()
        .find(|node| node.kind == NodeKind::Rule(Rule::ScriptBody))
        .ok_or_else(|| {
            ParseError::new(
                "script-body fragment requires an executable expression",
                0,
                source.len(),
            )
        })
}

#[cfg(test)]
mod entry_test;

fn expand_patterns(source: &str, node: &mut SyntaxNode) -> Result<()> {
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        if node.kind == NodeKind::Rule(Rule::RefutablePrefix) {
            let fragment = source.get(node.start..node.end).ok_or_else(|| {
                ParseError::new("invalid refutable prefix span", node.start, node.end)
            })?;
            let lexical = terlan_lexer::lex(fragment)
                .map_err(|errors| diagnostics::lexical(errors, node.start))?;
            let arrow = lexical
                .iter()
                .rev()
                .find(|token| token.kind == terlan_lexer::token::TokenKind::LtMinus)
                .ok_or_else(|| {
                    ParseError::new(
                        "refutable prefix has no binding arrow",
                        node.start,
                        node.end,
                    )
                })?;
            let pattern_source = &fragment[..arrow.start];
            let pattern = fragments::parse(
                tokens(pattern_source, node.start, false)?,
                fragments::Entry::Pattern,
            )
            .map_err(|error| diagnostics::generated(error, node.start + pattern_source.len()))?;
            node.children = vec![
                pattern,
                SyntaxNode::terminal("<-", node.start + arrow.start, node.start + arrow.end),
            ];
            continue;
        }
        pending.extend(node.children.iter_mut().rev());
    }
    Ok(())
}
