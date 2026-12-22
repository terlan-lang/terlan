//! Terlan scanner ABI selection. This module contains no syntax productions;
//! every production and regular token pattern comes from the authored EBNF.
use crate::{GeneratedParser, GenerationError};
use std::collections::BTreeSet;
use terlan_grammar::ebnf::{EbnfGrammarContract, EbnfGrammarExpr, EbnfGrammarExprKind as Kind};
use terlan_grammar::Rule;

/// Generates the requested Terlan parser entries with built-in lexical and predicate bindings.
pub fn generate(
    grammar: &EbnfGrammarContract,
    entries: &[Rule<'_>],
) -> Result<GeneratedParser, GenerationError> {
    let mut required = BTreeSet::new();
    for entry in entries {
        if let Some(root) = grammar.rule(*entry) {
            predicates(
                grammar,
                &root.expr,
                &mut BTreeSet::from([root.name.as_str()]),
                &mut required,
            );
        }
    }
    let bindings: Vec<_> = [
        "end of input after optional whitespace and comments",
        "internal entry marker for configuration metadata",
        "internal entry marker for expression fragments",
        "internal entry marker for pattern fragments",
        "internal entry marker for type fragments",
        "start of a named callable declaration",
        "annotation keyword introducing a schema declaration",
        "start of a configuration declaration",
        "opening parenthesis of a receiver declaration",
        "opening bracket of a binary layout",
        "SQL payload with balanced braces and interpolation islands outside quoted text and nested comments",
        "opaque source text whose unescaped braces are balanced",
        "double-quoted text with balanced interpolation islands and backslash escapes",
        "pattern followed by <- in binding position",
        "opening parenthesis of a lambda expression",
        "opening bracket of generic arguments followed by call parentheses",
        "opening brace immediately adjacent to a custom raw macro name",
        "opening parenthesis of an untyped function clause",
        "dot immediately followed by a name or private field marker",
        "dot followed by an opening brace after optional trivia",
        "arrow starting a typed function or constructor body",
        "opening brace of a nominal keyed value or pattern",
        "opening brace of a built-in HTML raw block",
        "semicolon separating expressions inside a lambda body",
        "semicolon separating if clauses",
        "semicolon separating constructor clauses",
        "trailing semicolon before a closing brace",
    ].into_iter().filter(|predicate| required.contains(predicate)).collect();
    crate::generate_with_lexical_rules(
        grammar,
        entries,
        &bindings,
        &[Rule::LowerIdent, Rule::UpperIdent, Rule::Int, Rule::Float],
    )
}

fn predicates<'a>(
    grammar: &'a EbnfGrammarContract,
    expr: &'a EbnfGrammarExpr,
    visited: &mut BTreeSet<&'a str>,
    found: &mut BTreeSet<&'a str>,
) {
    match &expr.kind {
        Kind::Nonterminal { name } if visited.insert(name.as_str()) => {
            if let Some(rule) = grammar.rule(name.as_rule()) {
                predicates(grammar, &rule.expr, visited, found);
            }
        }
        Kind::Special { text } => {
            found.insert(text);
        }
        Kind::Sequence { items } | Kind::Alternation { items } => {
            for item in items {
                predicates(grammar, item, visited, found);
            }
        }
        Kind::Group { expr }
        | Kind::Optional { expr }
        | Kind::Repetition { expr }
        | Kind::OneOrMore { expr } => predicates(grammar, expr, visited, found),
        _ => {}
    }
}
