//! Internal entry selection; all recognition remains in the authored EBNF.
use super::{ParserToken, SyntaxNode, SyntaxSpecParser, Token, TERMINALS};
use lalrpop_util::ParseError;
use terlan_grammar::tree::NodeKind;
use terlan_grammar::Rule;

pub(super) enum Entry {
    Expression,
    Pattern,
    Type,
}

pub(super) fn parse(
    mut input: Vec<ParserToken>,
    entry: Entry,
) -> Result<SyntaxNode, ParseError<usize, Token, String>> {
    let (marker, rule) = match entry {
        Entry::Expression => (
            "@predicate:internal entry marker for expression fragments",
            Rule::Expr,
        ),
        Entry::Pattern => (
            "@predicate:internal entry marker for pattern fragments",
            Rule::Pattern,
        ),
        Entry::Type => (
            "@predicate:internal entry marker for type fragments",
            Rule::TypeExpr,
        ),
    };
    let token = |name| {
        TERMINALS
            .iter()
            .find(|(label, _)| *label == name)
            .expect("authored fragment entry token")
            .1
    };
    let eof = token("@predicate:end of input after optional whitespace and comments");
    let start = input
        .first()
        .and_then(|item| item.as_ref().ok())
        .map_or(0, |item| item.0);
    let end = input
        .last()
        .and_then(|item| item.as_ref().ok())
        .map_or(start, |item| item.2);
    input.insert(0, Ok((start, token(marker), start)));
    input.push(Ok((end, eof, end)));
    let tree = SyntaxSpecParser::new().parse(input).map_err(|error| {
        // Keep implicit-EOF behavior: source diagnostics account for trailing
        // trivia, while successful fragment nodes retain their lexical spans.
        match error {
            ParseError::UnrecognizedToken {
                token: (location, value, _),
                expected,
            } if value == eof => ParseError::UnrecognizedEof { location, expected },
            error => error,
        }
    })?;
    Ok(tree
        .children
        .into_iter()
        .find(|node| matches!(node.kind, NodeKind::Rule(name) if name == rule))
        .expect("authored fragment entry result"))
}
