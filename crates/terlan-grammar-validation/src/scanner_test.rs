//! Scanner integration validation: grammar-generated IDs, no syntax productions.
use crate::{
    external,
    scanner_tokens::{Token, TERMINALS},
};
use terlan_grammar::tree::NodeKind;

fn scan(source: &str) -> Vec<Result<(usize, Token, usize), String>> {
    let mut tokens = Vec::new();
    let mut offset = 0;
    while offset < source.len() {
        let c = source[offset..].chars().next().unwrap();
        if c.is_whitespace() {
            offset += c.len_utf8();
            continue;
        }
        let start = offset;
        let terminal = if c.is_ascii_alphabetic() {
            while offset < source.len() && source.as_bytes()[offset].is_ascii_alphanumeric() {
                offset += 1;
            }
            let word = &source[start..offset];
            if TERMINALS.iter().any(|(name, _)| *name == word) {
                word
            } else {
                "@predicate:identifier"
            }
        } else {
            let Some(literal) = TERMINALS
                .iter()
                .map(|(name, _)| name)
                .filter(|item| {
                    !item.starts_with("@predicate:") && source[offset..].starts_with(**item)
                })
                .max_by_key(|item| item.len())
            else {
                tokens.push(Err(format!("unknown character at {offset}")));
                break;
            };
            offset += literal.len();
            literal
        };
        let token = TERMINALS
            .iter()
            .find(|(name, _)| *name == terminal)
            .unwrap()
            .1;
        tokens.push(Ok((start, token, offset)));
    }
    tokens
}

#[test]
fn scanner_predicates_preserve_identifier_text_spans() {
    let source = "fn (value:T) next(value) -> value + 1.";
    let tree = external::ProgramParser::new().parse(scan(source)).unwrap();
    fn names<'a>(
        node: &terlan_grammar::tree::SyntaxNode,
        source: &'a str,
        output: &mut Vec<&'a str>,
    ) {
        if node.kind == NodeKind::Terminal("@predicate:identifier") {
            output.push(&source[node.start..node.end]);
        }
        for child in &node.children {
            names(child, source, output);
        }
    }
    let mut found = Vec::new();
    names(&tree, source, &mut found);
    assert_eq!(found, ["value", "next", "value", "value"]);
    assert!(external::ProgramParser::new()
        .parse(scan("fn f() -> @."))
        .is_err());
}
