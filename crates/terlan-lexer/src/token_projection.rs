//! Token-inspection protocol labels. This is lexical projection, not source
//! recognition: syntax is owned by the generated EBNF parser.
use crate::{
    span::Span,
    token::{Token, TokenKind},
    LexError,
};
use terlan_syntax_types::boundary_types::LalrpopSyntaxTokenOutput;

/// Projects non-EOF lexer tokens into stable syntax-boundary token records.
/// Unrepresentable token kinds return a lexical error with their source span.
pub fn project(tokens: &[Token]) -> Result<Vec<LalrpopSyntaxTokenOutput>, LexError> {
    tokens
        .iter()
        .filter(|token| token.kind != TokenKind::EOF)
        .map(|token| {
            // Only Terlan tokens are eligible for contextual keyword labels.
            let terminal = if token.kind == TokenKind::SqlRawText {
                "sql-raw-text"
            } else if token.kind == TokenKind::String && token.text.starts_with('\'') {
                "raw-quoted-text"
            } else if token.text == "_" {
                "_"
            } else {
                match token.text.as_str() {
                    "annotation" => "annotation",
                    "applies_to" => "applies_to",
                    "as" => "as",
                    "Bool" => "Bool",
                    "config" => "config",
                    "css" => "css",
                    "default" => "default",
                    "else" => "else",
                    "exists" => "exists",
                    "false" => "false",
                    "file" => "file",
                    "Float" => "Float",
                    "from" => "from",
                    "function" => "function",
                    "html" => "html",
                    "Int" => "Int",
                    "machine" => "machine",
                    "markdown" => "markdown",
                    "method" => "method",
                    "mut" => "mut",
                    "Name" => "Name",
                    "not" => "not",
                    "opaque_type" => "opaque_type",
                    "quote" => "quote",
                    "repeatable" => "repeatable",
                    "required" => "required",
                    "shape" => "shape",
                    "static" => "static",
                    "String" => "String",
                    "target" => "target",
                    "true" => "true",
                    "Type" => "Type",
                    "unquote" => "unquote",
                    _ => match token.kind {
                        TokenKind::Module => "module",
                        TokenKind::Pub => "pub",
                        TokenKind::Const => "const",
                        TokenKind::Macro => "macro",
                        TokenKind::Constructor => "constructor",
                        TokenKind::Export => "export",
                        TokenKind::Import => "import",
                        TokenKind::Type => "type",
                        TokenKind::Nominal => "nominal",
                        TokenKind::Opaque => "opaque",
                        TokenKind::Trait => "trait",
                        TokenKind::Impl => "impl",
                        TokenKind::Implements => "implements",
                        TokenKind::Includes => "includes",
                        TokenKind::For => "for",
                        TokenKind::Template => "template",
                        TokenKind::Where => "where",
                        TokenKind::Extends => "extends",
                        TokenKind::Struct => "struct",
                        TokenKind::Case => "case",
                        TokenKind::Of => "of",
                        TokenKind::End => "end",
                        TokenKind::Try => "try",
                        TokenKind::Catch => "catch",
                        TokenKind::After => "after",
                        TokenKind::Fun => "fun",
                        TokenKind::Let => "let",
                        TokenKind::If => "if",
                        TokenKind::When => "when",
                        TokenKind::With => "with",
                        TokenKind::And => "and",
                        TokenKind::In => "in",
                        TokenKind::Or => "or",
                        TokenKind::Atom => "atom",
                        TokenKind::Ident => "lower-ident",
                        TokenKind::Var => "upper-ident",
                        TokenKind::Int => "int",
                        TokenKind::Float => "float",
                        TokenKind::String => "string",
                        TokenKind::RawEscape => "raw-escape",
                        TokenKind::SqlRawText => {
                            unreachable!("SQL was projected before keyword lookup")
                        }
                        TokenKind::Binary => "binary",
                        TokenKind::LParen => "(",
                        TokenKind::RParen => ")",
                        TokenKind::LBracket => "[",
                        TokenKind::RBracket => "]",
                        TokenKind::LBrace => "{",
                        TokenKind::RBrace => "}",
                        TokenKind::Hash => "#",
                        TokenKind::Comma => ",",
                        TokenKind::Dot => ".",
                        TokenKind::DotDot => "..",
                        TokenKind::Ellipsis => "...",
                        TokenKind::Colon => ":",
                        TokenKind::Semicolon => ";",
                        TokenKind::Pipe => "|",
                        TokenKind::BitAnd => "&",
                        TokenKind::BitXor => "^",
                        TokenKind::BitNot => "~",
                        TokenKind::ShiftLeft => "<<",
                        TokenKind::ShiftRight => ">>",
                        TokenKind::Arrow => "->",
                        TokenKind::FatArrow => "=>",
                        TokenKind::Equals => "=",
                        TokenKind::EqEq => "==",
                        TokenKind::EqEqEq => "===",
                        TokenKind::NotEq => "!=",
                        TokenKind::NotEqEq => "!==",
                        TokenKind::Plus => "+",
                        TokenKind::Minus => "-",
                        TokenKind::Star => "*",
                        TokenKind::Slash => "/",
                        TokenKind::DivRem => "div",
                        TokenKind::Rem => "rem",
                        TokenKind::Bang => "!",
                        TokenKind::Question => "?",
                        TokenKind::Dollar => "$",
                        TokenKind::At => "@",
                        TokenKind::Lt => "<",
                        TokenKind::Gt => ">",
                        TokenKind::LtEq => "<=",
                        TokenKind::GtEq => ">=",
                        TokenKind::LtMinus => "<-",
                        TokenKind::Comment => "comment",
                        TokenKind::DocBlockComment => "doc-block",
                        TokenKind::DocComment => "doc",
                        TokenKind::ModuleDocComment => "module-doc",
                        TokenKind::RawText => {
                            return Err(LexError {
                                message: "invalid token".into(),
                                span: Span::new(token.start, token.start),
                            })
                        }
                        TokenKind::EOF => unreachable!("EOF is omitted from token inspection"),
                    },
                }
            };
            Ok(LalrpopSyntaxTokenOutput {
                terminal,
                span: token.span(),
            })
        })
        .collect()
}
