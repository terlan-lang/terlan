use super::*;
use terlan_grammar::{ebnf::compile_ebnf, syntax_contract::canonical_terlan_syntax_contract};

fn recognizer(source: &str) -> Recognizer {
    Recognizer::new(&compile_ebnf(source).unwrap()).unwrap()
}

#[test]
fn handles_left_recursion_ambiguity_and_complete_input() {
    let grammar = recognizer(r#"Start ::= Start "+" Start | "x" ."#);
    for source in ["x", "x+x", "x+x+x"] {
        assert_eq!(
            grammar.recognizes(OwnedRule::External("Start".into()), source),
            Ok(true),
            "{source}"
        );
    }
    for source in ["", "x+", "x x", "xyz", "x trailing"] {
        assert_eq!(
            grammar.recognizes(OwnedRule::External("Start".into()), source),
            Ok(false),
            "{source}"
        );
    }
}

#[test]
fn handles_nullable_cycles_and_late_nullable_completion() {
    let grammar = recognizer(r#"Start ::= Empty Empty { [ "x" ] } . Empty ::= [ Empty ] ."#);
    for source in ["", "x", "x x x"] {
        assert_eq!(
            grammar.recognizes(OwnedRule::External("Start".into()), source),
            Ok(true)
        );
    }
    assert_eq!(
        grammar.recognizes(OwnedRule::External("Start".into()), "y"),
        Ok(false)
    );
    let grammar = recognizer(r#"Start ::= "x"+ ."#);
    assert_eq!(
        grammar.recognizes(OwnedRule::External("Start".into()), ""),
        Ok(false)
    );
    assert_eq!(
        grammar.recognizes(OwnedRule::External("Start".into()), "x x"),
        Ok(true)
    );
}

#[test]
fn errors_are_not_syntax_rejections() {
    let grammar = recognizer("Start ::= ? opaque syntax ? .");
    assert!(grammar
        .recognizes(OwnedRule::External("Start".into()), "input")
        .unwrap_err()
        .contains("unsupported"));
    assert!(grammar
        .recognizes(OwnedRule::External("Missing".into()), "")
        .is_err());
    let grammar = recognizer(r#"Start ::= { "x" } ."#);
    assert!(grammar
        .recognizes_with_budget(OwnedRule::External("Start".into()), "x", 1)
        .unwrap_err()
        .contains("budget"));
    assert!(grammar
        .recognizes(OwnedRule::External("Start".into()), &"x".repeat(16_385))
        .is_err());
    assert!(Recognizer::new(&compile_ebnf("Start ::= Missing .").unwrap()).is_err());
}

#[test]
fn lexical_roots_use_the_grammar_and_preserve_token_boundaries() {
    let grammar = Recognizer::new(&canonical_terlan_syntax_contract().unwrap()).unwrap();
    for (rule, source) in [
        (OwnedRule::LowerIdent, "some_name9"),
        (OwnedRule::UpperIdent, "Thing"),
        (OwnedRule::Binding, "_value"),
        (OwnedRule::Int, "0xff"),
        (OwnedRule::Int, "0b101"),
        (OwnedRule::Int, "0o17"),
        (OwnedRule::Float, "1.25e-3"),
        (OwnedRule::Float, "12e2"),
        (OwnedRule::Expr, "0xFE+1"),
        (OwnedRule::Expr, "a <= b"),
        (OwnedRule::StringLiteral, r#""hello \"世界\"""#),
        (
            OwnedRule::SyntaxSpec,
            "module contract.Cases. // trailing\n",
        ),
        (OwnedRule::SyntaxSpec, "modulecontract.Cases."),
        (
            OwnedRule::SyntaxSpec,
            "/* before */ module /* between */ contract.Cases.",
        ),
    ] {
        assert_eq!(
            grammar.recognizes(rule.clone(), source),
            Ok(true),
            "{rule}: {source}"
        );
    }
    for (rule, source) in [
        (OwnedRule::LowerIdent, "module"),
        (OwnedRule::LowerIdent, "ab cd"),
        (OwnedRule::Binding, "_ value"),
        (OwnedRule::Int, "0b102"),
        (OwnedRule::Int, "1.0"),
        (OwnedRule::Int, "123abc"),
        (OwnedRule::Float, "1e+"),
        (OwnedRule::StringLiteral, r#""unterminated"#),
        (OwnedRule::Declaration, "modulecontract.Cases."),
        (OwnedRule::Expr, "a < = b"),
    ] {
        assert_eq!(
            grammar.recognizes(rule.clone(), source),
            Ok(false),
            "{rule}: {source}"
        );
    }
    let changed = recognizer(r#"Start ::= LowerIdent . LowerIdent ::= "only" ."#);
    assert_eq!(
        changed.recognizes(OwnedRule::External("Start".into()), "only"),
        Ok(true)
    );
    assert_eq!(
        changed.recognizes(OwnedRule::External("Start".into()), "other"),
        Ok(false)
    );
}

#[test]
fn raw_blocks_balance_delimiters_without_interpreting_payloads() {
    let grammar = Recognizer::new(&canonical_terlan_syntax_contract().unwrap()).unwrap();
    for source in [
        "{}",
        "{ outer { inner } }",
        r#"{ "}" '{' }"#,
        "{/* } */ body // {\n done}",
        r"{ \{ \} }",
        "{ 世界 }",
        r#"{ "escaped \" } quote" }"#,
    ] {
        assert_eq!(
            grammar.recognizes(OwnedRule::RawBlock, source),
            Ok(true),
            "{source}"
        );
    }
    for source in [
        "{",
        "{{}",
        "{}}",
        r#"{ "unterminated }"#,
        "{/* unterminated }",
        "{// no closing brace }",
        r"{ \}",
        "{} trailing",
    ] {
        assert_eq!(
            grammar.recognizes(OwnedRule::RawBlock, source),
            Ok(false),
            "{source}"
        );
    }
    let source = "{ /* leading */ 世界 { nested }  } trailing";
    let end = raw_text_end(source, 1).unwrap();
    assert_eq!(&source[1..end], " /* leading */ 世界 { nested }  ");
    assert_eq!(&source[end..], "} trailing");
}
