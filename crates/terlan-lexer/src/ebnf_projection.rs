//! Named scanner ABI for the EBNF-generated parser. No parser dependency is
//! needed: generated terminal names are supplied by the caller.
mod callable;
mod schema;

use crate::{lalrpop_projection as projection, lex, token::TokenKind};

/// Grammar terminal identity and byte range projected from the original source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedToken {
    pub terminal: String,
    pub start: usize,
    pub end: usize,
}

/// A scanner failure with byte offsets into the original source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionError {
    pub message: String,
    pub span: crate::span::Span,
}
impl ProjectionError {
    fn new(message: impl Into<String>, start: usize, end: usize) -> Self {
        Self {
            message: message.into(),
            span: crate::span::Span::new(start, end),
        }
    }
}
impl std::fmt::Display for ProjectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ProjectionError {}

/// Projects source tokens, preserving the original byte extent of collapsed
/// payloads. Unknown terminals are rejected by the generated-parser adapter.
pub fn project(
    source: &str,
    terminals: &[&str],
    lexical_rules: &[(&str, &str)],
) -> Result<Vec<ProjectedToken>, ProjectionError> {
    let rules = LexicalRules::compile(lexical_rules.iter().copied())?;
    project_with_rules(source, &rules, |name| terminals.contains(&name))
}

/// Anchored patterns for a single grammar. The generated parser can share
/// these across files while grammar validation supplies independent rules.
pub struct LexicalRules<'a>(std::collections::BTreeMap<&'a str, regex::Regex>);

impl<'a> LexicalRules<'a> {
    /// Compile before scanning, including rules unused by the current file.
    pub fn compile(
        rules: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self, ProjectionError> {
        rules
            .into_iter()
            .map(|(name, pattern)| {
                regex::Regex::new(&format!("\\A(?:{pattern})\\z"))
                    .map(|pattern| (name, pattern))
                    .map_err(|error| {
                        ProjectionError::new(format!("invalid lexical rule: {error}"), 0, 0)
                    })
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }
}

/// Project with a reusable grammar and the terminals allowed by this entry.
pub fn project_with_rules(
    source: &str,
    rules: &LexicalRules<'_>,
    has_terminal: impl Fn(&str) -> bool,
) -> Result<Vec<ProjectedToken>, ProjectionError> {
    let named_callables = has_terminal("@predicate:start of a named callable declaration");
    let configuration = has_terminal("@predicate:start of a configuration declaration");
    let annotations =
        has_terminal("@predicate:annotation keyword introducing a schema declaration");
    let tokens = lex(source).map_err(|errors| {
        let error = errors
            .into_iter()
            .next()
            .expect("lexer failure contains a diagnostic");
        ProjectionError {
            message: error.message,
            span: error.span,
        }
    })?;
    let callables = callable::boundaries(&tokens);
    let schemas = schema::keywords(&tokens);
    let configs = schema::config_keywords(&tokens);
    let config_blocks: Vec<_> = configs
        .iter()
        .filter_map(|&start| {
            let close = projection::config_raw_declaration_end(&tokens, start)?;
            let mut following = tokens
                .iter()
                .enumerate()
                .skip(start + 1)
                .filter(|(_, token)| !projection::is_trivia(&token.kind));
            following.next()?; // Configuration name.
            following
                .next()
                .filter(|(_, token)| token.kind == TokenKind::LBrace)
                .map(|(index, _)| (index, close))
        })
        .collect();
    let config_opens: Vec<_> = config_blocks.iter().map(|(open, _)| *open).collect();
    let arrows = projection::function_body_arrow_indices(&tokens);
    let lambdas = projection::lambda_opening_indices(&tokens, &arrows);
    let refutable = projection::refutable_pattern_ranges(&tokens);
    let lambda_semicolons = projection::lambda_sequence_semicolon_indices(&tokens, &lambdas);
    let if_semicolons = projection::if_clause_semicolon_indices(&tokens);
    let mut result = Vec::new();
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        if projection::is_trivia(&token.kind) || token.kind == TokenKind::EOF {
            index += 1;
            continue;
        }
        if named_callables && callables.starts.binary_search(&index).is_ok() {
            result.push(ProjectedToken {
                terminal: "@predicate:start of a named callable declaration".into(),
                start: token.start,
                end: token.start,
            });
        }
        if configuration && configs.binary_search(&index).is_ok() {
            result.push(ProjectedToken {
                terminal: "@predicate:start of a configuration declaration".into(),
                start: token.start,
                end: token.start,
            });
        }
        if let Some(&(_, close)) = config_blocks.iter().find(|&&(open, _)| open == index) {
            result.push(ProjectedToken {
                terminal: "{".into(),
                start: token.start,
                end: token.end,
            });
            result.push(ProjectedToken {
                terminal: "@predicate:opaque source text whose unescaped braces are balanced"
                    .into(),
                start: token.end,
                end: tokens[close].start,
            });
            result.push(ProjectedToken {
                terminal: "}".into(),
                start: tokens[close].start,
                end: tokens[close].end,
            });
            index = close + 1;
            continue;
        }
        let mut end = token.end;
        let name = if let Some(&(_, close)) = refutable.iter().find(|&&(start, _)| start == index) {
            end = tokens[close].end;
            index = close;
            "@predicate:pattern followed by <- in binding position"
        } else if let Some(close) =
            projection::expression_raw_macro_end(&tokens, index).filter(|_| {
                !(token.text == "sql"
                    && tokens[index + 1..]
                        .iter()
                        .find(|next| !projection::is_trivia(&next.kind))
                        .is_some_and(|next| next.kind == TokenKind::LBracket)
                    || tokens
                        .iter()
                        .enumerate()
                        .skip(index + 1)
                        .find(|(_, next)| !projection::is_trivia(&next.kind))
                        .is_some_and(|(next, _)| config_opens.contains(&next)))
            })
        {
            let open = (index + 1..close)
                .find(|&i| tokens[i].kind == TokenKind::LBrace)
                .ok_or_else(|| {
                    ProjectionError::new("raw macro has no opening brace", token.start, token.end)
                })?;
            let html = token.text == "html";
            result.push(ProjectedToken {
                terminal: if html { "html" } else { "@lexical:LowerIdent" }.into(),
                start: token.start,
                end: token.end,
            });
            result.push(ProjectedToken {
                terminal: if html {
                    "@predicate:opening brace of a built-in HTML raw block"
                } else {
                    "@predicate:opening brace immediately adjacent to a custom raw macro name"
                }
                .into(),
                start: tokens[open].start,
                end: tokens[open].end,
            });
            result.push(ProjectedToken {
                terminal: "@predicate:opaque source text whose unescaped braces are balanced"
                    .into(),
                start: tokens[open].end,
                end: tokens[close].start,
            });
            result.push(ProjectedToken {
                terminal: "}".into(),
                start: tokens[close].start,
                end: tokens[close].end,
            });
            index = close + 1;
            continue;
        } else if annotations && schemas.binary_search(&index).is_ok() {
            "@predicate:annotation keyword introducing a schema declaration"
        } else if arrows.contains(&index) {
            "@predicate:arrow starting a typed function or constructor body"
        } else if callables.receiver_opens.binary_search(&index).is_ok() {
            "@predicate:opening parenthesis of a receiver declaration"
        } else if lambdas.contains(&index) {
            "@predicate:opening parenthesis of a lambda expression"
        } else if token.kind == TokenKind::Dot
            && tokens[index + 1..]
                .iter()
                .find(|next| !projection::is_trivia(&next.kind))
                .is_some_and(|next| next.kind == TokenKind::LBrace)
        {
            "@predicate:dot followed by an opening brace after optional trivia"
        } else if projection::tight_dot(&tokens, index) {
            "@predicate:dot immediately followed by a name or private field marker"
        } else if projection::is_binary_layout_open(&tokens, index) {
            "@predicate:opening bracket of a binary layout"
        } else if callables
            .type_parameter_opens
            .binary_search(&index)
            .is_err()
            && projection::is_generic_call_open(&tokens, index)
        {
            "@predicate:opening bracket of generic arguments followed by call parentheses"
        } else if callables.clause_opens.binary_search(&index).is_ok()
            || projection::is_function_clause_open(&tokens, index)
        {
            "@predicate:opening parenthesis of an untyped function clause"
        } else if callables
            .constructor_separators
            .binary_search(&index)
            .is_ok()
        {
            "@predicate:semicolon separating constructor clauses"
        } else if lambda_semicolons.binary_search(&index).is_ok() {
            "@predicate:semicolon separating expressions inside a lambda body"
        } else if if_semicolons.binary_search(&index).is_ok() {
            "@predicate:semicolon separating if clauses"
        } else if token.kind == TokenKind::Semicolon
            && tokens[index + 1..]
                .iter()
                .find(|next| !projection::is_trivia(&next.kind))
                .is_some_and(|next| next.kind == TokenKind::RBrace)
        {
            "@predicate:trailing semicolon before a closing brace"
        } else if config_opens.contains(&index) {
            "{"
        } else if projection::is_nominal_keyed_open(&tokens, index) {
            "@predicate:opening brace of a nominal keyed value or pattern"
        } else {
            match token.kind {
                TokenKind::SqlRawText => "@predicate:SQL payload with balanced braces and interpolation islands outside quoted text and nested comments",
                _ if token.text == "_" => "_",
                // SQL is a contextual introducer only for the balanced typed raw
                // form; calls, bindings and declarations retain the identifier.
                TokenKind::Atom if token.text == "sql" && projection::expression_raw_macro_end(&tokens, index).is_none() => "@lexical:LowerIdent",
                TokenKind::Atom | TokenKind::Ident if has_terminal(&token.text) => &token.text,
                TokenKind::Atom | TokenKind::Ident => "@lexical:LowerIdent",
                TokenKind::Var if token.text == "Binary" && tokens.iter().enumerate().skip(index + 1)
                    .find(|(_, next)| !projection::is_trivia(&next.kind))
                    .is_some_and(|(opening, _)| projection::is_binary_layout_open(&tokens, opening)) => "Binary",
                TokenKind::Var if token.text == "Atom" && {
                    let mut following = tokens[index + 1..].iter().filter(|next| !projection::is_trivia(&next.kind));
                    following.next().is_some_and(|next| next.kind == TokenKind::LBracket)
                        && following.next().is_some_and(|next| next.kind == TokenKind::String)
                } => "Atom",
                TokenKind::Var => "@lexical:UpperIdent",
                TokenKind::Int => "@lexical:Int",
                TokenKind::Float => "@lexical:Float",
                TokenKind::Binary => return Err(ProjectionError::new(
                    "Vm binary literal syntax is not valid Terlan source; use a normal string literal",
                    token.start, token.end,
                )),
                TokenKind::String if token.text.starts_with('\'') => {
                    return Err(ProjectionError::new(
                        "single-quoted text is only valid inside an embedded raw block",
                        token.start, token.end,
                    ));
                }
                TokenKind::String => "@predicate:double-quoted text with balanced interpolation islands and backslash escapes",
                _ => &token.text,
            }
        };
        if name.starts_with("@lexical:") {
            let pattern = rules.0.get(name).ok_or_else(|| {
                ProjectionError::new("missing lexical contract", token.start, end)
            })?;
            if !pattern.is_match(&source[token.start..end]) {
                let message = match token.kind {
                    TokenKind::Float if token.text.contains('_') => {
                        "floating-point literals cannot contain underscores. Remove the digit separators"
                    }
                    TokenKind::Int if token.text.contains('_') => {
                        "place a single underscore between digits in an integer literal"
                    }
                    _ => "invalid literal or identifier",
                };
                return Err(ProjectionError::new(message, token.start, end));
            }
        }
        result.push(ProjectedToken {
            terminal: name.into(),
            start: token.start,
            end,
        });
        index += 1;
    }
    Ok(result)
}
