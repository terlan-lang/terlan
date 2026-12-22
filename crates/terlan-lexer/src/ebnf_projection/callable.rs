//! Delimiter lookahead for the EBNF callable-start predicate. This identifies
//! the signature boundary only; the generated grammar validates its contents.
use crate::{
    lalrpop_projection::is_trivia,
    token::{Token, TokenKind},
};

#[derive(Default)]
pub(super) struct Boundaries {
    pub starts: Vec<usize>,
    pub constructor_separators: Vec<usize>,
    pub clause_opens: Vec<usize>,
    pub receiver_opens: Vec<usize>,
    pub type_parameter_opens: Vec<usize>,
}

pub(super) fn boundaries(tokens: &[Token]) -> Boundaries {
    let significant: Vec<_> = tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| !is_trivia(&token.kind))
        .collect();
    let mut closes = vec![None; significant.len()];
    let mut depths = vec![0; significant.len()];
    let mut declaration_scopes = vec![true; significant.len()];
    let mut stack = Vec::new();
    for (index, (_, token)) in significant.iter().enumerate() {
        depths[index] = stack.len();
        declaration_scopes[index] = !stack.iter().any(|&open: &usize| {
            matches!(
                significant[open].1.kind,
                TokenKind::LParen | TokenKind::LBracket
            )
        });
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => stack.push(index),
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                if let Some(open) = stack.pop() {
                    let matched = matches!(
                        (&significant[open].1.kind, &token.kind),
                        (TokenKind::LParen, TokenKind::RParen)
                            | (TokenKind::LBracket, TokenKind::RBracket)
                            | (TokenKind::LBrace, TokenKind::RBrace)
                    );
                    if matched {
                        closes[open] = Some(index);
                    }
                }
            }
            _ => {}
        }
    }
    let kind = |index: usize| significant.get(index).map(|(_, token)| &token.kind);
    let mut result = Boundaries::default();
    let mut constructor_end = 0;
    for (index, (original, token)) in significant.iter().enumerate() {
        // Only a new typed parameter list ends the previous constructor
        // body. Skip generic bounds and use the same balanced delimiters as
        // named functions, including nested function types and defaults.
        if token.kind == TokenKind::Constructor && depths[index] == 0 {
            let mut body = index + 2;
            if kind(body) == Some(&TokenKind::LBracket) {
                let Some(close) = closes[body] else { continue };
                body = close + 1;
            }
            if kind(body) == Some(&TokenKind::LBrace) {
                constructor_end = closes[body].unwrap_or(0);
            }
        }
        if index < constructor_end
            && depths[index] == 1
            && token.kind == TokenKind::Semicolon
            && kind(index + 1) == Some(&TokenKind::LParen)
            && closes[index + 1].is_some_and(|close| kind(close + 1) == Some(&TokenKind::Colon))
        {
            result.constructor_separators.push(*original);
        }
        if !declaration_scopes[index]
            || !matches!(
                token.kind,
                TokenKind::Atom | TokenKind::Ident | TokenKind::Var
            )
        {
            continue;
        }
        let mut cursor = index + 1;
        let generic_open = (kind(cursor) == Some(&TokenKind::LBracket)).then_some(cursor);
        if kind(cursor) == Some(&TokenKind::LBracket) {
            let Some(close) = closes[cursor] else {
                continue;
            };
            cursor = close + 1;
        }
        if kind(cursor) != Some(&TokenKind::LParen) {
            continue;
        }
        let opening = cursor;
        let Some(close) = closes[cursor] else {
            continue;
        };
        cursor = close + 1;
        if kind(cursor) == Some(&TokenKind::Colon) {
            result.starts.push(*original);
        } else if depths[index] == 0
            && matches!(kind(cursor), Some(TokenKind::Arrow | TokenKind::Where))
            && !(index > 0
                && kind(index - 1) == Some(&TokenKind::Dot)
                && significant[index - 1].1.end == token.start)
            && (index == 0
                || matches!(
                    kind(index - 1),
                    Some(
                        TokenKind::Dot
                            | TokenKind::Semicolon
                            | TokenKind::Pub
                            | TokenKind::Macro
                            | TokenKind::RBrace
                            | TokenKind::Atom
                            | TokenKind::Ident
                    )
                ))
        {
            result.starts.push(*original);
            result.clause_opens.push(significant[opening].0);
        }
        if result.starts.last() == Some(original) {
            if let Some(open) = generic_open {
                result.type_parameter_opens.push(significant[open].0);
            }
        }
    }
    for (open, close) in closes.iter().enumerate() {
        if kind(open) != Some(&TokenKind::LParen) {
            continue;
        }
        if let Some((index, _)) = close.and_then(|close| significant.get(close + 1)) {
            if result.starts.binary_search(index).is_ok() {
                result.receiver_opens.push(significant[open].0);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructor_separators_require_a_typed_head_in_the_same_body() {
        let source = r#"constructor Box[T => {id: Int}] {
            (x: T): Box[T] -> first(); (next()); Box {item: x};
            // An overload may begin after trivia and contain nested types.
            (x: T, f: (T) -> T): Box[T] -> Box {item: f(x)}
        }."#;
        let tokens = crate::lex(source).unwrap();
        let indices = boundaries(&tokens).constructor_separators;
        assert_eq!(indices.len(), 1);
        assert!(source[tokens[indices[0]].start..].starts_with(";\n            //"));
    }

    #[test]
    fn identifies_signatures_without_parsing_their_parameters() {
        let source = "plain(): Int. generic[T: Show[T]](x: T): T. const answer(): Int -> 42. (self: Thing) read(): Int. trait View { render(): String. }";
        let tokens = crate::lex(source).unwrap();
        let names: Vec<_> = boundaries(&tokens)
            .starts
            .iter()
            .map(|&index| tokens[index].text.as_str())
            .collect();
        assert_eq!(names, ["plain", "generic", "answer", "read", "render"]);
    }

    #[test]
    fn trailing_constraint_lists_do_not_form_callable_boundaries() {
        let source = "legacy[T](value: T)[Show[T]]: T. current[T: Show[T]](value: T): T.";
        let tokens = crate::lex(source).unwrap();
        let names: Vec<_> = boundaries(&tokens)
            .starts
            .iter()
            .map(|&index| tokens[index].text.as_str())
            .collect();
        assert_eq!(names, ["current"]);
    }

    #[test]
    fn calls_and_lambdas_are_not_named_declarations() {
        for source in [
            "run(1)",
            "run[Int](1)",
            "items[0]",
            "(x: Int) -> x",
            "broken(x: Int",
            "(Some(value): Option[Int])",
        ] {
            assert!(
                boundaries(&crate::lex(source).unwrap()).starts.is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn generic_clause_functions_and_guards_share_the_boundary() {
        let tokens =
            crate::lex("choose[T](Some(x)) where x.ready() -> x; choose(None) -> 0.").unwrap();
        let found = boundaries(&tokens);
        assert_eq!(found.starts.len(), 2);
        assert_eq!(found.clause_opens.len(), 2);
        assert_eq!(found.type_parameter_opens.len(), 1);
        assert!(found
            .starts
            .iter()
            .all(|&index| tokens[index].text == "choose"));
    }

    #[test]
    fn expression_clause_heads_are_not_function_declarations() {
        for source in [
            "if { ready(value) -> true; check(value) -> false; _ -> false }",
            "if { session.tools and (method == name or method == other) -> value }",
        ] {
            assert!(
                boundaries(&crate::lex(source).unwrap()).starts.is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn receiver_openings_require_a_following_named_signature() {
        for source in [
            "(self: Thing) read(): Int.",
            "(mut as: Thing) write(x: Int): Unit.",
            "trait T { (self: Thing) read(): Int. }",
        ] {
            let tokens = crate::lex(source).unwrap();
            assert_eq!(boundaries(&tokens).receiver_opens.len(), 1, "{source}");
        }
        for source in ["(mut as Int)", "(x: Int) -> x", "call(value)"] {
            assert!(
                boundaries(&crate::lex(source).unwrap())
                    .receiver_opens
                    .is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn trivia_and_nested_default_values_preserve_name_offsets() {
        let source = "// header\nname[T](x: T = make(1, [2])) /* gap */ : T.";
        let tokens = crate::lex(source).unwrap();
        let names = boundaries(&tokens).starts;
        assert_eq!(names.len(), 1);
        assert_eq!(tokens[names[0]].start, source.find("name").unwrap());
    }
}
