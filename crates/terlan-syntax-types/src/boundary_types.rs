//! Stable token protocol at the independently compiled parser boundary.
use terlan_grammar::span::Span;

/// Schema emitted at the lexer/generated-parser boundary.
pub const LALRPOP_SYNTAX_OUTPUT_SCHEMA: &str = "terlan.lalrpop-syntax-output.v1";

/// A single generated-parser token with its original source span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LalrpopSyntaxTokenOutput {
    /// Canonical terminal name used by the generated grammar.
    pub terminal: &'static str,
    /// Exact byte span inherited from the canonical lexer token.
    pub span: Span,
}
/// Versioned output from the generated parser's first stable boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LalrpopSyntaxOutput {
    /// Versioned output schema.
    pub schema: &'static str,
    /// Content identity of the canonical EBNF contract.
    pub grammar_identity: String,
    /// Span-preserving generated-parser token projection.
    pub tokens: Vec<LalrpopSyntaxTokenOutput>,
}

/// Module identity recognized by the first real generated syntax production.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LalrpopModuleHeaderOutput {
    /// Canonical dotted module name.
    pub module_name: String,
    /// Span covering the complete module declaration.
    pub span: Span,
}

impl LalrpopSyntaxOutput {
    /// Constructs the generated parser's versioned token projection.
    pub fn new(
        grammar_identity: &str,
        tokens: Vec<LalrpopSyntaxTokenOutput>,
    ) -> LalrpopSyntaxOutput {
        LalrpopSyntaxOutput {
            schema: LALRPOP_SYNTAX_OUTPUT_SCHEMA,
            grammar_identity: grammar_identity.to_string(),
            tokens,
        }
    }
}
