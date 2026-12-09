//! Stable diagnostics for generated-parser failures.

use lalrpop_util::ParseError as LalrpopParseError;

use super::super::{
    lalrpop_projection::is_trivia,
    span::Span,
    token::{Token, TokenKind},
};
use super::{LalrpopBoundaryError, LalrpopLexicalError, LalrpopToken};

pub(super) fn lalrpop_error(
    error: LalrpopParseError<usize, LalrpopToken, LalrpopLexicalError>,
) -> LalrpopBoundaryError {
    match error {
        LalrpopParseError::InvalidToken { location } => LalrpopBoundaryError {
            message: "invalid token".to_string(),
            span: Span::new(location, location),
        },
        LalrpopParseError::UnrecognizedEof { location, expected } => LalrpopBoundaryError {
            message: expected_message("unexpected end of input", &expected),
            span: Span::new(location, location),
        },
        LalrpopParseError::UnrecognizedToken {
            token: (start, _, end),
            expected,
        } => LalrpopBoundaryError {
            message: expected_message("unexpected token", &expected),
            span: Span::new(start, end),
        },
        LalrpopParseError::ExtraToken {
            token: (start, _, end),
        } => LalrpopBoundaryError {
            message: "unexpected trailing token".to_string(),
            span: Span::new(start, end),
        },
        LalrpopParseError::User { error } => LalrpopBoundaryError {
            message: error.to_string(),
            span: Span::new(0, 0),
        },
    }
}

fn expected_message(prefix: &str, expected: &[String]) -> String {
    let mut readable = expected
        .iter()
        .filter_map(|terminal| readable_terminal(terminal))
        .collect::<Vec<_>>();
    readable.sort();
    readable.dedup();
    match readable.len() {
        0 => prefix.to_string(),
        1..=4 => format!("{prefix}; expected {}", readable.join(" or ")),
        _ if expected.iter().any(|token| token == "\"int\"") => {
            format!("{prefix}; expected an expression")
        }
        _ => format!("{prefix}; check the syntax before this location"),
    }
}

/// Only source-language words and symbols may cross the parser boundary.
fn readable_terminal(terminal: &str) -> Option<String> {
    let token: String = serde_json::from_str(terminal).ok()?;
    let description = match token.as_str() {
        "tight-dot" | "selector-dot" => ".",
        "generic-call-[" | "cast-type-[" | "binary-layout-[" => "[",
        "lambda-(" | "function-clause-(" => "(",
        "nominal-keyed-{" | "refutable-when-{" => "{",
        "if-clause-;" | "lambda-sequence-;" | "closing-;" => ";",
        "function-body-arrow" => "->",
        "int" => return Some("an integer".into()),
        "float" => return Some("a number".into()),
        "string" => return Some("a string literal".into()),
        "binary" => return Some("a binary literal".into()),
        "atom" | "upper-ident" | "Name" => return Some("a name".into()),
        "opaque_type" => return Some("an opaque type declaration".into()),
        token
            if matches!(
                token,
                "module"
                    | "pub"
                    | "const"
                    | "macro"
                    | "constructor"
                    | "export"
                    | "import"
                    | "type"
                    | "nominal"
                    | "opaque"
                    | "trait"
                    | "impl"
                    | "implements"
                    | "includes"
                    | "for"
                    | "template"
                    | "where"
                    | "extends"
                    | "struct"
                    | "case"
                    | "try"
                    | "catch"
                    | "after"
                    | "let"
                    | "if"
                    | "when"
                    | "with"
                    | "and"
                    | "in"
                    | "or"
                    | "not"
                    | "annotation"
                    | "applies_to"
                    | "as"
                    | "Bool"
                    | "config"
                    | "css"
                    | "default"
                    | "else"
                    | "exists"
                    | "false"
                    | "file"
                    | "Float"
                    | "from"
                    | "function"
                    | "html"
                    | "Int"
                    | "machine"
                    | "markdown"
                    | "method"
                    | "mut"
                    | "quote"
                    | "repeatable"
                    | "required"
                    | "shape"
                    | "static"
                    | "String"
                    | "target"
                    | "true"
                    | "Type"
                    | "unquote"
                    | "sql"
                    | "("
                    | ")"
                    | "["
                    | "]"
                    | "{"
                    | "}"
                    | "."
                    | ".."
                    | "..."
                    | ":"
                    | ";"
                    | ","
                    | "#"
                    | "_"
                    | "|"
                    | "&"
                    | "^"
                    | "~"
                    | "<<"
                    | ">>"
                    | "->"
                    | "=>"
                    | "="
                    | "=="
                    | "==="
                    | "!="
                    | "!=="
                    | "+"
                    | "-"
                    | "*"
                    | "/"
                    | "div"
                    | "rem"
                    | "!"
                    | "?"
                    | "$"
                    | "@"
                    | "<"
                    | ">"
                    | "<="
                    | ">="
                    | "<-"
            ) =>
        {
            token
        }
        _ => return None,
    };
    Some(format!("`{description}`"))
}

pub(super) fn module_parse_error(
    error: LalrpopParseError<usize, LalrpopToken, LalrpopLexicalError>,
    tokens: &[Token],
) -> LalrpopBoundaryError {
    if let LalrpopParseError::UnrecognizedEof { location, expected } = &error {
        let mut delimiters = Vec::new();
        for token in tokens {
            match token.kind {
                TokenKind::LParen => delimiters.push(")"),
                TokenKind::LBracket => delimiters.push("]"),
                TokenKind::LBrace => delimiters.push("}"),
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    delimiters.pop();
                }
                _ => {}
            }
        }
        let message = if let Some(closing) = delimiters.last() {
            Some(format!("expected `{closing}` before the end of the file"))
        } else if expected.iter().any(|terminal| terminal == "\".\"") {
            let point = tokens
                .iter()
                .rev()
                .find(|token| !is_trivia(&token.kind) && token.kind != TokenKind::EOF)
                .map_or(*location, |token| token.end);
            return LalrpopBoundaryError {
                message: "expected `.` after this declaration".to_string(),
                span: Span::new(point, point),
            };
        } else {
            None
        };
        if let Some(message) = message {
            return LalrpopBoundaryError {
                message,
                span: Span::new(*location, *location),
            };
        }
    }
    lalrpop_error(error)
}
