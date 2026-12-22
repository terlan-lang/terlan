use crate::Token;
use terlan_grammar::span::Span;

/// Stable parser diagnostic. Spans are UTF-8 byte offsets in the caller's source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub span: Span,
}
impl ParseError {
    pub(crate) fn new(message: impl Into<String>, start: usize, end: usize) -> Self {
        Self {
            message: message.into(),
            span: Span::new(start, end),
        }
    }
}
impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ParseError {}

pub(crate) fn lexical(errors: Vec<terlan_lexer::LexError>, offset: usize) -> ParseError {
    let error = errors
        .into_iter()
        .next()
        .expect("lexer failure contains a diagnostic");
    ParseError::new(
        error.message,
        offset + error.span.start,
        offset + error.span.end,
    )
}

pub(crate) fn generated(
    error: lalrpop_util::ParseError<usize, Token, String>,
    end_of_input: usize,
) -> ParseError {
    use lalrpop_util::ParseError as Generated;
    match error {
        Generated::InvalidToken { location } => {
            ParseError::new("invalid token", location, location)
        }
        Generated::UnrecognizedEof { expected, .. } => ParseError::new(
            expected_message("unexpected end of input", &expected),
            end_of_input,
            end_of_input,
        ),
        Generated::UnrecognizedToken {
            token: (start, token, end),
            expected,
        } => {
            let eof = crate::TERMINALS.iter().any(|(name, value)| {
                *value == token
                    && *name == "@predicate:end of input after optional whitespace and comments"
            });
            ParseError::new(
                expected_message(
                    if eof {
                        "unexpected end of input"
                    } else {
                        "unexpected token"
                    },
                    &expected,
                ),
                start,
                end,
            )
        }
        Generated::ExtraToken {
            token: (start, _, end),
        } => ParseError::new("unexpected trailing token", start, end),
        Generated::User { error } => ParseError::new(error, 0, 0),
    }
}

fn expected_message(prefix: &str, expected: &[String]) -> String {
    let mut readable = expected
        .iter()
        .filter_map(|value| readable_terminal(value))
        .collect::<Vec<_>>();
    readable.sort();
    readable.dedup();
    match readable.len() {
        0 => prefix.into(),
        1..=4 => format!("{prefix}; expected {}", readable.join(" or ")),
        _ if readable.iter().any(|value| value == "an integer") => {
            format!("{prefix}; expected an expression")
        }
        _ => format!("{prefix}; check the syntax before this location"),
    }
}

fn readable_terminal(terminal: &str) -> Option<String> {
    let token = terminal.strip_prefix('"')?.strip_suffix('"')?;
    let symbol = match token {
        "@lexical:LowerIdent" | "@lexical:UpperIdent" => return Some("a name".into()),
        "@lexical:Int" => return Some("an integer".into()),
        "@lexical:Float" => return Some("a number".into()),
        "@predicate:double-quoted text with balanced interpolation islands and backslash escapes" => return Some("a string literal".into()),
        "@predicate:dot immediately followed by a name or private field marker" |
        "@predicate:dot followed by an opening brace after optional trivia" => ".",
        "@predicate:opening parenthesis of a lambda expression" |
        "@predicate:opening parenthesis of a receiver declaration" |
        "@predicate:opening parenthesis of an untyped function clause" => "(",
        "@predicate:opening bracket of generic arguments followed by call parentheses" |
        "@predicate:opening bracket of a binary layout" => "[",
        "@predicate:opening brace of a nominal keyed value or pattern" |
        "@predicate:opening brace of a built-in HTML raw block" |
        "@predicate:opening brace immediately adjacent to a custom raw macro name" => "{",
        "@predicate:semicolon separating expressions inside a lambda body" |
        "@predicate:semicolon separating if clauses" |
        "@predicate:semicolon separating constructor clauses" |
        "@predicate:trailing semicolon before a closing brace" => ";",
        "@predicate:arrow starting a typed function or constructor body" => "->",
        "@predicate:annotation keyword introducing a schema declaration" => "annotation",
        token if token.starts_with('@') => return None,
        token => token,
    };
    Some(format!("`{symbol}`"))
}

// Improve diagnostics using the generated parser's actual failure token and
// expected terminals. No second recognizer or speculative parse is involved.
pub(crate) fn expression(
    error: lalrpop_util::ParseError<usize, Token, String>,
    end: usize,
) -> ParseError {
    if let lalrpop_util::ParseError::UnrecognizedToken {
        token: (_, token, _),
        ..
    } = &error
    {
        if crate::TERMINALS
            .iter()
            .any(|(name, value)| *name == "=" && value == token)
        {
            return ParseError::new(
                terlan_syntax_types::lalrpop_syntax::PLAIN_ASSIGNMENT_DIAGNOSTIC,
                0,
                end,
            );
        }
    }
    generated(error, end)
}

pub(crate) fn source(
    error: lalrpop_util::ParseError<usize, Token, String>,
    end: usize,
    last_token_end: usize,
) -> ParseError {
    if let lalrpop_util::ParseError::UnrecognizedToken {
        token: (_, token, _),
        expected,
    } = &error
    {
        let eof = crate::TERMINALS.iter().any(|(name, value)| {
            value == token
                && *name == "@predicate:end of input after optional whitespace and comments"
        });
        if eof && expected.iter().any(|name| name == "\".\"") {
            return ParseError::new(
                "expected `.` after this declaration",
                last_token_end,
                last_token_end,
            );
        }
    }
    generated(error, end)
}

/// Attach the embedded-language context without reparsing the failed type.
pub(crate) fn with_source_context(source: &str, mut error: ParseError) -> ParseError {
    use terlan_lexer::{lalrpop_projection as projection, token::TokenKind};
    let Ok(tokens) = terlan_lexer::lex(source) else {
        return error;
    };
    for (index, token) in tokens.iter().enumerate() {
        if token.text != "sql" || projection::expression_raw_macro_end(&tokens, index).is_none() {
            continue;
        }
        let Some(open) =
            (index + 1..tokens.len()).find(|&index| !projection::is_trivia(&tokens[index].kind))
        else {
            continue;
        };
        if tokens[open].kind != TokenKind::LBracket {
            continue;
        }
        let mut depth = 0usize;
        for token in &tokens[open..] {
            match token.kind {
                TokenKind::LBracket => depth += 1,
                TokenKind::RBracket => {
                    depth -= 1;
                    if depth == 0 {
                        if error.span.start >= tokens[open].end && error.span.start <= token.start {
                            error.message = format!("invalid SQL result type: {}", error.message);
                            return error;
                        }
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    error
}
