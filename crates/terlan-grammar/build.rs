//! Generate rule identities from the same tokens the EBNF reader consumes.
#[path = "src/ebnf_lexer.rs"]
mod ebnf_lexer;
#[path = "src/span.rs"]
mod span;

use ebnf_lexer::{EbnfLexer, EbnfTokenKind};
use std::fmt::Write;

fn main() {
    let source = "../../docs/grammar/TERLAN_SYNTAX_SPEC.ebnf";
    println!("cargo:rerun-if-changed={source}");
    println!("cargo:rerun-if-changed=src/ebnf_lexer.rs");
    println!("cargo:rerun-if-changed=src/span.rs");
    let text = std::fs::read_to_string(source).expect("canonical EBNF");
    let tokens = EbnfLexer::new(&text)
        .lex()
        .expect("tokenize canonical EBNF");
    let mut variants = String::new();
    for pair in tokens.windows(2) {
        if let (EbnfTokenKind::Identifier(name), EbnfTokenKind::Define) =
            (&pair[0].kind, &pair[1].kind)
        {
            // Preserve the exact contract spelling independently of Rust casing.
            let mut variant = name.clone();
            if variant.bytes().all(|byte| byte.is_ascii_uppercase()) {
                variant[1..].make_ascii_lowercase();
            }
            writeln!(variants, "    {variant} => {name:?},").unwrap();
        }
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(
        out.join("rules.rs"),
        format!("grammar_rules! {{\n{variants}}}\n"),
    )
    .unwrap();
}
