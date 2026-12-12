//! Source scanning and contextual-token detection, independent of parser generation.
pub use terlan_grammar::span;
pub use terlan_syntax_types::token;
pub mod lalrpop_projection;
pub mod lexer;
pub mod sql_regions;
pub mod string_interpolation;
pub use lexer::{lex, LexError};
pub mod ebnf_projection;
#[cfg(test)]
mod projection_test;

pub mod token_projection;
