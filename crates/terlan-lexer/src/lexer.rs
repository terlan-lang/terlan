use crate::{
    span::Span,
    token::{Token, TokenKind},
};

/// Lexical diagnostic emitted before parsing.
///
/// Inputs:
/// - Invalid source character sequences or unterminated lexical forms.
///
/// Output:
/// - User-facing error message and source span.
///
/// Transformation:
/// - Packages lexer failures in a parser-independent shape.
#[derive(Debug, Clone)]
pub struct LexError {
    pub message: String,
    pub span: Span,
}

/// Tokenizes Terlan source text.
///
/// Inputs:
/// - `input`: complete source text for one module or snippet.
///
/// Output:
/// - Ordered tokens ending in `EOF`, or collected lexical errors.
///
/// Transformation:
/// - Scans comments, docs, strings, binaries, operators, identifiers,
///   keywords, and literals into parser tokens while preserving source spans.
pub fn lex(input: &str) -> Result<Vec<Token>, Vec<LexError>> {
    let chars: Vec<char> = input.chars().collect();
    let mut byte_offsets = input
        .char_indices()
        .map(|(offset, _)| offset)
        .collect::<Vec<_>>();
    byte_offsets.push(input.len());
    let mut tokens = Vec::new();
    let mut errors = Vec::new();
    let mut i = 0usize;
    let mut raw_depth = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        let raw_kind = if ch == '{' && raw_depth == 0 {
            raw_block_kind(&tokens, byte_offsets[i])
        } else {
            None
        };
        if matches!(raw_kind, Some(RawBlockKind::Sql)) {
            let Some(close) = super::sql_regions::sql_raw_block_end(&chars, i + 1) else {
                errors.push(LexError {
                    message: "unterminated typed SQL payload".to_string(),
                    span: byte_span(&byte_offsets, i, chars.len()),
                });
                break;
            };
            tokens.push(Token::new(
                TokenKind::LBrace,
                "{",
                byte_offsets[i],
                byte_offsets[i + 1],
            ));
            tokens.push(Token::new(
                TokenKind::SqlRawText,
                chars[i + 1..close].iter().collect::<String>(),
                byte_offsets[i + 1],
                byte_offsets[close],
            ));
            tokens.push(Token::new(
                TokenKind::RBrace,
                "}",
                byte_offsets[close],
                byte_offsets[close + 1],
            ));
            i = close + 1;
            continue;
        }

        if ch.is_whitespace() {
            i += 1;
            continue;
        }

        if ch == '\\' && raw_depth > 0 {
            if i + 1 == chars.len() {
                errors.push(LexError {
                    message: "unterminated raw escape".to_string(),
                    span: byte_span(&byte_offsets, i, chars.len()),
                });
                break;
            }
            tokens.push(Token::new(
                TokenKind::RawEscape,
                chars[i..i + 2].iter().collect::<String>(),
                byte_offsets[i],
                byte_offsets[i + 2],
            ));
            i += 2;
            continue;
        }

        if ch == '/' && i + 2 < chars.len() && chars[i + 1] == '*' && chars[i + 2] == '*' {
            let start = i;
            match parse_block_comment(&chars, i) {
                Some((text, end)) => {
                    if doc_block_contains_nested_doc_start(&text) {
                        errors.push(LexError {
                            message: "nested documentation block comments are not supported"
                                .to_string(),
                            span: byte_span(&byte_offsets, start, end),
                        });
                        break;
                    }
                    tokens.push(Token::new(
                        TokenKind::DocBlockComment,
                        normalize_doc_block_comment_text(&text),
                        byte_offsets[start],
                        byte_offsets[end],
                    ));
                    i = end;
                    continue;
                }
                None => {
                    errors.push(LexError {
                        message: "unterminated documentation block comment".to_string(),
                        span: byte_span(&byte_offsets, i, chars.len()),
                    });
                    break;
                }
            }
        }

        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            match parse_block_comment(&chars, i) {
                Some((text, end)) => {
                    tokens.push(Token::new(
                        TokenKind::Comment,
                        text,
                        byte_offsets[i],
                        byte_offsets[end],
                    ));
                    i = end;
                    continue;
                }
                None => {
                    errors.push(LexError {
                        message: "unterminated block comment".to_string(),
                        span: byte_span(&byte_offsets, i, chars.len()),
                    });
                    break;
                }
            }
        }

        if ch == '/' && i + 2 < chars.len() && chars[i + 1] == '/' && chars[i + 2] == '/' {
            let start = i;
            i += 3;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            let text = normalize_doc_comment_text(&chars[start + 3..i]);
            tokens.push(Token::new(
                TokenKind::DocComment,
                text,
                byte_offsets[start],
                byte_offsets[i],
            ));
            continue;
        }

        if ch == '/' && i + 2 < chars.len() && chars[i + 1] == '/' && chars[i + 2] == '!' {
            let start = i;
            i += 3;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            let text = normalize_doc_comment_text(&chars[start + 3..i]);
            tokens.push(Token::new(
                TokenKind::ModuleDocComment,
                text,
                byte_offsets[start],
                byte_offsets[i],
            ));
            continue;
        }

        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            tokens.push(Token::new(
                TokenKind::Comment,
                text,
                byte_offsets[start],
                byte_offsets[i],
            ));
            continue;
        }

        if ch == '%' {
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            tokens.push(Token::new(
                TokenKind::Comment,
                text,
                byte_offsets[start],
                byte_offsets[i],
            ));
            continue;
        }

        if ch == '"' {
            match parse_string(&chars, i) {
                Some((text, end)) => {
                    if let Some(invalid) =
                        super::string_interpolation::invalid_escape(&chars, i, end)
                    {
                        errors.push(LexError {
                            message: "unsupported string escape".to_string(),
                            span: byte_span(&byte_offsets, invalid, (invalid + 2).min(chars.len())),
                        });
                        break;
                    }
                    tokens.push(Token::new(
                        TokenKind::String,
                        text,
                        byte_offsets[i],
                        byte_offsets[end],
                    ));
                    i = end;
                    continue;
                }
                None => {
                    errors.push(LexError {
                        message: "unterminated string literal".to_string(),
                        span: byte_span(&byte_offsets, i, chars.len()),
                    });
                    break;
                }
            }
        }

        if ch == '\'' {
            match parse_raw_quoted_text(&chars, i) {
                Some((text, end)) => {
                    tokens.push(Token::new(
                        TokenKind::String,
                        text,
                        byte_offsets[i],
                        byte_offsets[end],
                    ));
                    i = end;
                    continue;
                }
                None => {
                    errors.push(LexError {
                        message: "unterminated string literal".to_string(),
                        span: byte_span(&byte_offsets, i, chars.len()),
                    });
                    break;
                }
            }
        }

        if ch == '<'
            && i + 1 < chars.len()
            && chars[i + 1] == '<'
            && previous_token_can_end_expression(&tokens)
        {
            tokens.push(Token::new(
                TokenKind::ShiftLeft,
                "<<",
                byte_offsets[i],
                byte_offsets[i + 2],
            ));
            i += 2;
            continue;
        }

        if ch == '<' && i + 1 < chars.len() && chars[i + 1] == '<' {
            if let Some((text, end)) = parse_binary(&chars, i) {
                tokens.push(Token::new(
                    TokenKind::Binary,
                    text,
                    byte_offsets[i],
                    byte_offsets[end],
                ));
                i = end;
                continue;
            }
        }

        if i + 1 < chars.len() && matches!((chars[i], chars[i + 1]), ('&', '&') | ('|', '|')) {
            let replacement = if ch == '&' { "and" } else { "or" };
            errors.push(LexError {
                message: format!(
                    "symbolic Boolean operators are not supported; use `{replacement}`"
                ),
                span: byte_span(&byte_offsets, i, i + 2),
            });
            i += 2;
            continue;
        }

        if let Some((kind, text, end)) = match_two_char_token(&chars, i) {
            tokens.push(Token::new(kind, text, byte_offsets[i], byte_offsets[end]));
            i = end;
            continue;
        }

        let (kind, text, end) = match ch {
            '(' => (TokenKind::LParen, "(".to_string(), i + 1),
            ')' => (TokenKind::RParen, ")".to_string(), i + 1),
            '[' => (TokenKind::LBracket, "[".to_string(), i + 1),
            ']' => (TokenKind::RBracket, "]".to_string(), i + 1),
            '{' => (TokenKind::LBrace, "{".to_string(), i + 1),
            '}' => (TokenKind::RBrace, "}".to_string(), i + 1),
            '#' => (TokenKind::Hash, "#".to_string(), i + 1),
            ',' => (TokenKind::Comma, ",".to_string(), i + 1),
            '.' => (TokenKind::Dot, ".".to_string(), i + 1),
            ':' => (TokenKind::Colon, ":".to_string(), i + 1),
            ';' => (TokenKind::Semicolon, ";".to_string(), i + 1),
            '|' => (TokenKind::Pipe, "|".to_string(), i + 1),
            '&' => (TokenKind::BitAnd, "&".to_string(), i + 1),
            '^' => (TokenKind::BitXor, "^".to_string(), i + 1),
            '~' => (TokenKind::BitNot, "~".to_string(), i + 1),
            '+' => (TokenKind::Plus, "+".to_string(), i + 1),
            '-' => (TokenKind::Minus, "-".to_string(), i + 1),
            '*' => (TokenKind::Star, "*".to_string(), i + 1),
            '/' => (TokenKind::Slash, "/".to_string(), i + 1),
            '!' => (TokenKind::Bang, "!".to_string(), i + 1),
            '?' => (TokenKind::Question, "?".to_string(), i + 1),
            '$' => (TokenKind::Dollar, "$".to_string(), i + 1),
            '@' => (TokenKind::At, "@".to_string(), i + 1),
            '<' => (TokenKind::Lt, "<".to_string(), i + 1),
            '>' => (TokenKind::Gt, ">".to_string(), i + 1),
            _ => {
                if ch.is_ascii_digit() {
                    let (kind, text, end) = lex_number_token(&chars, i);
                    tokens.push(Token::new(kind, text, byte_offsets[i], byte_offsets[end]));
                    i = end;
                    continue;
                }

                if is_ident_start(ch) {
                    let start = i;
                    let mut j = i + 1;
                    while j < chars.len() && is_ident_continue(chars[j]) {
                        j += 1;
                    }
                    let text: String = chars[start..j].iter().collect();
                    let kind = match text.as_str() {
                        "module" => TokenKind::Module,
                        "pub" => TokenKind::Pub,
                        "const" => TokenKind::Const,
                        "macro" => TokenKind::Macro,
                        "constructor" => TokenKind::Constructor,
                        "export" => TokenKind::Export,
                        "import" => TokenKind::Import,
                        "type" => TokenKind::Type,
                        "nominal" => TokenKind::Nominal,
                        "opaque" => TokenKind::Opaque,
                        "trait" => TokenKind::Trait,
                        "impl" => TokenKind::Impl,
                        "implements" => TokenKind::Implements,
                        "includes" => TokenKind::Includes,
                        "for" => TokenKind::For,
                        "template" => TokenKind::Template,
                        "where" => TokenKind::Where,
                        "extends" => TokenKind::Extends,
                        "struct" => TokenKind::Struct,
                        "case" => TokenKind::Case,
                        "try" => TokenKind::Try,
                        "catch" => TokenKind::Catch,
                        "after" => TokenKind::After,
                        "let" => TokenKind::Let,
                        "if" => TokenKind::If,
                        "when" => TokenKind::When,
                        "with" => TokenKind::With,
                        "and" => TokenKind::And,
                        "in" => TokenKind::In,
                        "or" => TokenKind::Or,
                        "div" => TokenKind::DivRem,
                        "rem" => TokenKind::Rem,
                        _ => {
                            if ch.is_ascii_uppercase() {
                                TokenKind::Var
                            } else {
                                TokenKind::Atom
                            }
                        }
                    };
                    tokens.push(Token::new(kind, text, byte_offsets[start], byte_offsets[j]));
                    i = j;
                    continue;
                }

                if raw_depth > 0 {
                    tokens.push(Token::new(
                        TokenKind::RawText,
                        ch.to_string(),
                        byte_offsets[i],
                        byte_offsets[i + 1],
                    ));
                    i += 1;
                    continue;
                }
                errors.push(LexError {
                    message: format!("unrecognized character {:?}", ch),
                    span: byte_span(&byte_offsets, i, i + 1),
                });
                i += 1;
                continue;
            }
        };

        if kind == TokenKind::LBrace && (raw_depth > 0 || raw_kind.is_some()) {
            raw_depth += 1;
        } else if kind == TokenKind::RBrace {
            raw_depth = raw_depth.saturating_sub(1);
        }
        tokens.push(Token::new(kind, text, byte_offsets[i], byte_offsets[end]));
        i = end;
    }

    tokens.push(Token::new(TokenKind::EOF, "", input.len(), input.len()));

    if errors.is_empty() {
        Ok(tokens)
    } else {
        Err(errors)
    }
}

fn byte_span(byte_offsets: &[usize], start: usize, end: usize) -> Span {
    Span::new(byte_offsets[start], byte_offsets[end])
}

enum RawBlockKind {
    Generic,
    Sql,
}

/// Recognizes the lexical raw introducers without changing ordinary brace tokens.
fn raw_block_kind(tokens: &[Token], opening: usize) -> Option<RawBlockKind> {
    let mut preceding = tokens.iter().rev().filter(|token| {
        !matches!(
            token.kind,
            TokenKind::Comment
                | TokenKind::DocComment
                | TokenKind::DocBlockComment
                | TokenKind::ModuleDocComment
        )
    });
    let last = preceding.next()?;
    if last.kind == TokenKind::Atom {
        return (last.end == opening || last.text == "html").then_some(RawBlockKind::Generic);
    }
    if last.kind != TokenKind::RBracket {
        return None;
    }
    let mut depth = 1usize;
    while let Some(token) = preceding.next() {
        match token.kind {
            TokenKind::RBracket => depth += 1,
            TokenKind::LBracket => {
                depth -= 1;
                if depth == 0 {
                    return preceding
                        .next()
                        .filter(|name| name.kind == TokenKind::Atom && name.text == "sql")
                        .map(|_| RawBlockKind::Sql);
                }
            }
            _ => {}
        }
    }
    None
}

/// Lexes one numeric literal token from a digit-starting source position.
///
/// Inputs:
/// - `chars`: complete source as characters.
/// - `start`: index of the first digit in the numeric literal.
///
/// Output:
/// - Token kind, token text, and exclusive end index for the numeric token.
///
/// Transformation:
/// - Recognizes canonical prefixed integer forms `0b...`, `0x...`, and
///   `0o...` as integer tokens, and otherwise scans decimal integers and
///   finite-float candidates with optional scientific exponents.
fn lex_number_token(chars: &[char], start: usize) -> (TokenKind, String, usize) {
    if let Some(end) = prefixed_integer_literal_end(chars, start) {
        return (
            TokenKind::Int,
            chars[start..end].iter().collect::<String>(),
            end,
        );
    }

    // Keep each candidate intact so the EBNF lexical contract can reject
    // misplaced separators with a span covering the complete literal.
    let mut end = start + 1;
    let mut has_dot = false;
    while end < chars.len() && (chars[end].is_ascii_digit() || chars[end] == '_') {
        end += 1;
    }
    if end + 1 < chars.len()
        && chars[end] == '.'
        && chars[end + 1] != '.'
        && chars[end + 1].is_ascii_digit()
    {
        has_dot = true;
        end += 2;
        while end < chars.len() && (chars[end].is_ascii_digit() || chars[end] == '_') {
            end += 1;
        }
    }

    let exponent_end = scientific_exponent_end(chars, end);
    let has_exponent = exponent_end.is_some();
    if let Some(exponent_end) = exponent_end {
        end = exponent_end;
    }

    let kind = if has_dot || has_exponent {
        TokenKind::Float
    } else {
        TokenKind::Int
    };
    let text = chars[start..end].iter().collect::<String>();
    (kind, text, end)
}

/// Finds a complete scientific exponent immediately after a decimal literal.
///
/// Inputs:
/// - `chars`: complete source as characters.
/// - `start`: candidate `e` or `E` position.
///
/// Output:
/// - Exclusive exponent end when at least one exponent digit is present.
///
/// Transformation:
/// - Accepts an optional sign but leaves malformed exponent prefixes
///   unconsumed so the parser reports the trailing source rather than silently
///   changing the numeric value.
fn scientific_exponent_end(chars: &[char], start: usize) -> Option<usize> {
    if !matches!(chars.get(start), Some('e' | 'E')) {
        return None;
    }

    let mut end = start + 1;
    if matches!(chars.get(end), Some('+' | '-')) {
        end += 1;
    }
    if !chars.get(end).is_some_and(char::is_ascii_digit) {
        return None;
    }
    while end < chars.len() && (chars[end].is_ascii_digit() || chars[end] == '_') {
        end += 1;
    }
    Some(end)
}

/// Finds the exclusive end of a prefixed integer literal.
///
/// Inputs:
/// - `chars`: complete source as characters.
/// - `start`: index of the leading `0`.
///
/// Output:
/// - `Some(end)` when the source at `start` uses a recognized integer prefix
///   and has at least one body character; otherwise `None`.
///
/// Transformation:
/// - Consumes the prefix and following alphanumeric body as one token so the
///   parser can validate radix-specific digit correctness in one place.
fn prefixed_integer_literal_end(chars: &[char], start: usize) -> Option<usize> {
    if chars.get(start) != Some(&'0') || start + 2 >= chars.len() {
        return None;
    }

    let prefix = chars[start + 1];
    if !matches!(prefix, 'b' | 'x' | 'o') {
        return None;
    }

    let mut end = start + 2;
    while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
        end += 1;
    }

    (end > start + 2).then_some(end)
}

/// Matches multi-character punctuation and operator tokens.
///
/// Inputs:
/// - `chars`: complete source as characters.
/// - `i`: current scan index.
///
/// Output:
/// - Token kind, token text, and exclusive end index when a multi-character
///   token starts at `i`.
///
/// Transformation:
/// - Recognizes longest special cases first, then the stable two-character
///   operator set used by the parser.
fn match_two_char_token(chars: &[char], i: usize) -> Option<(TokenKind, String, usize)> {
    if i + 1 >= chars.len() {
        return None;
    }

    if i + 2 < chars.len() && chars[i] == '.' && chars[i + 1] == '.' && chars[i + 2] == '.' {
        return Some((TokenKind::Ellipsis, "...".to_string(), i + 3));
    }

    match (chars[i], chars[i + 1]) {
        ('.', '.') => Some((TokenKind::DotDot, "..".to_string(), i + 2)),
        ('-', '>') => Some((TokenKind::Arrow, "->".to_string(), i + 2)),
        ('=', '>') => Some((TokenKind::FatArrow, "=>".to_string(), i + 2)),
        (':', '=') => Some((TokenKind::Equals, ":=".to_string(), i + 2)),
        ('=', ':') if i + 2 < chars.len() && chars[i + 2] == '=' => {
            Some((TokenKind::EqEqEq, "=:=".to_string(), i + 3))
        }
        ('=', '/') if i + 2 < chars.len() && chars[i + 2] == '=' => {
            Some((TokenKind::NotEqEq, "=/=".to_string(), i + 3))
        }
        ('=', '=') => Some((TokenKind::EqEq, "==".to_string(), i + 2)),
        ('!', '=') => Some((TokenKind::NotEq, "!=".to_string(), i + 2)),
        ('/', '=') => Some((TokenKind::NotEq, "/=".to_string(), i + 2)),
        ('<', '-') => Some((TokenKind::LtMinus, "<-".to_string(), i + 2)),
        ('<', '=') => Some((TokenKind::LtEq, "<=".to_string(), i + 2)),
        ('>', '=') => Some((TokenKind::GtEq, ">=".to_string(), i + 2)),
        ('>', '>') => Some((TokenKind::ShiftRight, ">>".to_string(), i + 2)),
        ('=', _) => Some((TokenKind::Equals, "=".to_string(), i + 1)),
        _ => None,
    }
}

/// Returns whether `<<` follows a complete expression and is therefore a shift.
fn previous_token_can_end_expression(tokens: &[Token]) -> bool {
    tokens
        .iter()
        .rev()
        .find(|token| {
            !matches!(
                token.kind,
                TokenKind::Comment
                    | TokenKind::DocBlockComment
                    | TokenKind::DocComment
                    | TokenKind::ModuleDocComment
            )
        })
        .is_some_and(|token| {
            matches!(
                token.kind,
                TokenKind::Atom
                    | TokenKind::Ident
                    | TokenKind::Var
                    | TokenKind::Int
                    | TokenKind::Float
                    | TokenKind::String
                    | TokenKind::Binary
                    | TokenKind::RParen
                    | TokenKind::RBracket
                    | TokenKind::RBrace
            )
        })
}

/// Parses a double-quoted string literal.
///
/// Inputs:
/// - `chars`: complete source as characters.
/// - `start`: index of the opening quote.
///
/// Output:
/// - Exact string literal text and exclusive end index, or `None` if
///   unterminated.
///
/// Transformation:
/// - Scans through escaped characters without interpreting escape semantics.
fn parse_string(chars: &[char], start: usize) -> Option<(String, usize)> {
    let end = super::string_interpolation::string_end(chars, start, 0)?;
    Some((chars[start..end].iter().collect(), end))
}

/// Preserves single-quoted text for opaque embedded languages such as SQL.
///
/// Inputs:
/// - `chars`: complete source as characters.
/// - `start`: index of the opening quote.
///
/// Output:
/// - Exact literal text and exclusive end index, or `None` if unterminated.
///
/// Transformation:
/// - Preserves source text and skips escaped characters without decoding them.
fn parse_raw_quoted_text(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut i = start + 1;
    while i < chars.len() {
        if chars[i] == '\'' {
            let end = i + 1;
            return Some((chars[start..end].iter().collect(), end));
        }
        if chars[i] == '\\' && i + 1 < chars.len() {
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

/// Parses a `<<...>>` binary literal token.
///
/// Inputs:
/// - `chars`: complete source as characters.
/// - `start`: index of the first `<`.
///
/// Output:
/// - Exact binary literal text and exclusive end index, or `None` when the
///   literal is malformed or unterminated.
///
/// Transformation:
/// - Scans to the matching `>>` while allowing quoted string segments inside
///   the binary payload.
fn parse_binary(chars: &[char], start: usize) -> Option<(String, usize)> {
    if chars[start] != '<' || start + 1 >= chars.len() || chars[start + 1] != '<' {
        return None;
    }

    let mut i = start + 2;
    while i + 1 < chars.len() {
        if chars[i] == '>' && chars[i + 1] == '>' {
            return Some((chars[start..i + 2].iter().collect(), i + 2));
        }
        if chars[i] == '"' {
            if let Some((_, end)) = parse_string(chars, i) {
                i = end;
                continue;
            }
            return None;
        }
        i += 1;
    }

    None
}

/// Parses a C-style block comment and returns its exact source text.
///
/// Inputs:
/// - `chars`: complete source as characters.
/// - `start`: index of the opening `/` in `/*`.
///
/// Output:
/// - The complete block comment text and exclusive end offset, or `None` when
///   no terminating `*/` exists.
///
/// Transformation:
/// - Scans forward without nesting so public `/** ... */` docs and ordinary
///   `/* ... */` comments share the same low-level delimiter handling.
fn parse_block_comment(chars: &[char], start: usize) -> Option<(String, usize)> {
    if chars.get(start) != Some(&'/') || chars.get(start + 1) != Some(&'*') {
        return None;
    }

    let mut i = start + 2;
    while i + 1 < chars.len() {
        if chars[i] == '*' && chars[i + 1] == '/' {
            let end = i + 2;
            return Some((chars[start..end].iter().collect(), end));
        }
        i += 1;
    }

    None
}

/// Checks whether a public documentation block contains another doc opener.
///
/// Inputs:
/// - `text`: complete source text for a `/** ... */` block.
///
/// Output:
/// - `true` when the inner text contains another `/**` opener.
///
/// Transformation:
/// - Removes the outer documentation delimiters and searches only the inner
///   body so the opening delimiter itself is not treated as nested syntax.
fn doc_block_contains_nested_doc_start(text: &str) -> bool {
    text.strip_prefix("/**")
        .and_then(|value| value.strip_suffix("*/"))
        .is_some_and(|inner| inner.contains("/**"))
}

/// Normalizes one line documentation comment body.
///
/// Inputs:
/// - `chars`: characters after the `///` or `//!` marker up to newline.
///
/// Output:
/// - Documentation text with one leading space removed when present.
///
/// Transformation:
/// - Applies TypeDoc-style spacing so `/// Text` becomes `Text` while keeping
///   other content intact.
fn normalize_doc_comment_text(chars: &[char]) -> String {
    let text = chars.iter().collect::<String>();
    text.strip_prefix(' ').unwrap_or(&text).to_string()
}

/// Normalizes a canonical Terlan documentation block into public doc text.
///
/// Inputs:
/// - `text`: complete source text for a `/** ... */` block.
///
/// Output:
/// - Public documentation text with delimiters removed and leading `*` margins
///   stripped from each line.
///
/// Transformation:
/// - Removes the outer documentation delimiters, trims empty boundary lines,
///   and normalizes common JSDoc/TypeDoc formatting while preserving internal
///   blank lines and tag text for later documentation tooling.
fn normalize_doc_block_comment_text(text: &str) -> String {
    let inner = text
        .strip_prefix("/**")
        .and_then(|value| value.strip_suffix("*/"))
        .unwrap_or(text);
    let mut lines = inner
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix('*') {
                rest.strip_prefix(' ')
                    .unwrap_or(rest)
                    .trim_end()
                    .to_string()
            } else {
                trimmed.trim_end().to_string()
            }
        })
        .collect::<Vec<_>>();

    while lines.first().is_some_and(|line| line.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }

    lines.join("\n")
}

/// Returns whether a character can start a Terlan identifier token.
///
/// Inputs:
/// - `ch`: candidate source character.
///
/// Output:
/// - `true` for ASCII letters and underscore.
///
/// Transformation:
/// - Encodes the current lexer-level identifier start rule.
fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

/// Returns whether a character can continue a Terlan identifier token.
///
/// Inputs:
/// - `ch`: candidate source character.
///
/// Output:
/// - `true` for ASCII letters, digits, and underscore.
///
/// Transformation:
/// - Encodes the current lexer-level identifier continuation rule.
fn is_ident_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

#[cfg(test)]
#[path = "lexer_test.rs"]
#[cfg(test)]
mod lexer_test;
