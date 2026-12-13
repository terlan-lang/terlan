//! EBNF-generated recognition, isolated from scanning, lowering, and tests.
//! The production grammar is generated only from TERLAN_SYNTAX_SPEC.ebnf.
pub mod scanner_tokens {
    include!(concat!(env!("OUT_DIR"), "/canonical_program_tokens.rs"));
}
mod action_table;
lalrpop_util::lalrpop_mod!(pub canonical_program, "/packed_program.rs");
