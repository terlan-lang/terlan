//! Stable boundary for the EBNF-generated Terlan parser and lexical protocol.
use super::{
    lalrpop_projection::{is_trivia, tight_dot},
    lalrpop_syntax::{
        normalize_lalrpop_expression, validate_lalrpop_expression, LalrpopExpressionOutput,
        LalrpopFragmentOutput, LalrpopModuleSyntaxOutput,
    },
    lexer::lex,
    span::Span,
    syntax_contract::cached_canonical_terlan_syntax_contract_identity,
    token::{Token, TokenKind},
};
use std::fmt;
mod ebnf;
pub(crate) use ebnf::parse_module_header_tokens;
pub use ebnf::{
    parse_lalrpop_expression, parse_lalrpop_interface_syntax, parse_lalrpop_module_header,
    parse_lalrpop_module_syntax, parse_lalrpop_pattern, parse_lalrpop_type, parse_script_syntax,
};
pub use terlan_syntax_types::boundary_types::*;

/// Result produced by the generated parser boundary.
pub type LalrpopBoundaryResult<T> = Result<T, LalrpopBoundaryError>;

/// Stable generated-parser diagnostic mapped to the compiler span contract.
#[derive(Clone, PartialEq, Eq)]
pub struct LalrpopBoundaryError {
    /// Stable user-facing diagnostic text.
    pub message: String,
    /// Source span associated with the parser failure.
    pub span: Span,
}

impl fmt::Display for LalrpopBoundaryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl fmt::Debug for LalrpopBoundaryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

/// Detect a module even when a broken example needs parser diagnostics.
/// A module keyword in a string, comment or annotation is not a declaration.
pub(crate) fn has_module_declaration(source: &str) -> bool {
    let tokens = match lex(source) {
        Ok(tokens) => tokens,
        Err(errors) => {
            let Some(prefix) = errors.first().and_then(|e| source.get(..e.span.start)) else {
                return false;
            };
            let Ok(tokens) = lex(prefix) else {
                return false;
            };
            tokens
        }
    };
    module_keyword(&tokens).is_some()
}

pub(crate) fn module_keyword(tokens: &[Token]) -> Option<usize> {
    let mut at_start = true;
    for (index, token) in tokens.iter().enumerate() {
        if is_trivia(&token.kind) {
            continue;
        }
        if at_start && token.kind == TokenKind::Module {
            return Some(index);
        }
        at_start = token.kind == TokenKind::Dot && !tight_dot(tokens, index);
    }
    None
}

fn module_header_tokens(mut tokens: Vec<Token>) -> Vec<Token> {
    let Some(module) = module_keyword(&tokens) else {
        return tokens;
    };
    if let Some(end) = (module + 1..tokens.len())
        .find(|&index| tokens[index].kind == TokenKind::Dot && !tight_dot(&tokens, index))
    {
        tokens.truncate(end + 1);
    }
    tokens
}

fn lex_fragment(input: &str) -> LalrpopBoundaryResult<(Vec<Token>, String)> {
    let tokens = lex(input).map_err(|errors| {
        let first = errors.into_iter().next();
        LalrpopBoundaryError {
            message: first.as_ref().map_or_else(
                || "lexical failure".to_string(),
                |error| error.message.clone(),
            ),
            span: first.map_or_else(|| Span::new(0, 0), |error| error.span),
        }
    })?;
    ensure_generated_nesting_limit(&tokens)?;
    let identity = cached_canonical_terlan_syntax_contract_identity()
        .map_err(|_| LalrpopBoundaryError {
            message:
                "compiler syntax definitions could not be loaded; check the compiler installation"
                    .to_string(),
            span: Span::new(0, 0),
        })?
        .fingerprint;
    Ok((tokens, identity))
}

fn ensure_generated_nesting_limit(tokens: &[Token]) -> LalrpopBoundaryResult<()> {
    const MAX_SYNTACTIC_NESTING: usize = 64;
    let mut depth = 0usize;
    for token in tokens {
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                depth += 1;
                if depth > MAX_SYNTACTIC_NESTING {
                    return Err(LalrpopBoundaryError {
                        message: format!(
                            "source nesting depth exceeds maximum of {MAX_SYNTACTIC_NESTING}"
                        ),
                        span: Span::new(token.start, token.end),
                    });
                }
            }
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Returns lexical protocol tokens without invoking a syntax parser.
pub fn parse_lalrpop_token_output(input: &str) -> LalrpopBoundaryResult<LalrpopSyntaxOutput> {
    let (tokens, identity) = lex_fragment(input)?;
    let tokens =
        terlan_lexer::token_projection::project(&tokens).map_err(|error| LalrpopBoundaryError {
            message: error.message,
            span: error.span,
        })?;
    Ok(LalrpopSyntaxOutput::new(&identity, tokens))
}
