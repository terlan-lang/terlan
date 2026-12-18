//! EBNF contract reader and executable parser generation shared by Cargo and Terlan.

pub mod ebnf;
#[doc(hidden)]
pub mod ebnf_lexer;
pub mod span;
pub mod tree;

pub mod syntax_contract;

mod rule;
pub use rule::{OwnedRule, Rule};
