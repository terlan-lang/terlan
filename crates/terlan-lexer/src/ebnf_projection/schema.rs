//! Contextual schema keyword lookahead. Declaration contents remain EBNF-owned.
use crate::{
    lalrpop_projection::is_trivia,
    token::{Token, TokenKind},
};

pub(super) fn keywords(tokens: &[Token]) -> Vec<usize> {
    declaration_keywords(tokens, false)
}

pub(super) fn config_keywords(tokens: &[Token]) -> Vec<usize> {
    declaration_keywords(tokens, true)
}

fn declaration_keywords(tokens: &[Token], config: bool) -> Vec<usize> {
    let tokens: Vec<_> = tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| !is_trivia(&token.kind))
        .collect();
    let mut depth = 0usize;
    let mut result = Vec::new();
    for (index, (original, token)) in tokens.iter().enumerate() {
        if depth == 0
            && (if config {
                matches!(token.text.as_str(), "target" | "machine" | "static")
            } else {
                token.text == "annotation"
            })
            && (index == 0
                || matches!(
                    tokens[index - 1].1.kind,
                    TokenKind::Dot
                        | TokenKind::Pub
                        | TokenKind::RBrace
                        | TokenKind::Atom
                        | TokenKind::Ident
                ))
            && !(index > 0
                && tokens[index - 1].1.kind == TokenKind::Dot
                && tokens[index - 1].1.end == token.start)
            && (if config {
                config_header(&tokens[index + 1..], &token.text)
            } else {
                path_then_brace(&tokens[index + 1..])
            })
        {
            result.push(*original);
        }
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1)
            }
            _ => {}
        }
    }
    result
}

// Classify only the header boundary; the authored grammar validates its shape.
fn config_header(tokens: &[(usize, &Token)], kind: &str) -> bool {
    tokens.first().is_some_and(|(_, name)| {
        name.text
            .chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
    }) && tokens.get(1).is_some_and(|(_, next)| {
        matches!(
            next.kind,
            TokenKind::Dot | TokenKind::With | TokenKind::Colon | TokenKind::String
        ) || (kind == "target" && next.kind == TokenKind::LBrace)
    })
}

fn path_then_brace(tokens: &[(usize, &Token)]) -> bool {
    let mut index = 0;
    loop {
        let Some((_, name)) = tokens.get(index) else {
            return false;
        };
        if !name
            .text
            .chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
        {
            return false;
        }
        let Some((_, next)) = tokens.get(index + 1) else {
            return false;
        };
        if next.kind == TokenKind::LBrace {
            return true;
        }
        if next.kind != TokenKind::Dot {
            return false;
        }
        if tokens
            .get(index + 2)
            .is_none_or(|(_, part)| part.start != next.end)
        {
            return false;
        }
        index += 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_headers_do_not_capture_expression_uses() {
        for source in [
            "machine dev.",
            "target wasm with debug.fast.",
            "target wasm { debug: true }.",
            "static as: Int = 1.",
        ] {
            assert_eq!(
                config_keywords(&crate::lex(source).unwrap()).len(),
                1,
                "{source}"
            );
        }
        for source in [
            "machine as Int.",
            "machine as {}.",
            "static as {}.",
            "f(): Int -> machine as {}.",
            "use(target as {}).",
            "target = 1; target.",
        ] {
            assert!(
                config_keywords(&crate::lex(source).unwrap()).is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn schema_keyword_is_distinct_from_binding_cast_and_annotation_use() {
        for source in [
            "annotation tag {}.",
            "pub annotation build.mode {}.",
            "annotation build .mode {}.",
            "annotation as {}.",
        ] {
            assert_eq!(keywords(&crate::lex(source).unwrap()).len(), 1, "{source}");
        }
        for source in [
            "annotation as Int.",
            "f(): Int -> annotation as {}.",
            "annotation = 1; annotation.",
            "use(annotation as {}).",
            "@annotation{} run(): Int -> 1.",
        ] {
            assert!(
                keywords(&crate::lex(source).unwrap()).is_empty(),
                "{source}"
            );
        }
    }
}
