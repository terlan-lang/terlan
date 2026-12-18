//! Runs the existing source acceptance corpus without the monolithic compiler.
use crate::ebnf_recognizer::Recognizer;
use terlan_grammar::syntax_contract::validated_canonical_terlan_syntax_contract;
use terlan_grammar::OwnedRule;

#[test]
fn canonical_ebnf_acceptance_matches_shared_source_corpus() {
    let manifest: serde_json::Value = serde_json::from_str(include_str!(
        "../../../docs/grammar/fixtures/contract/syntax_conformance.json"
    ))
    .unwrap();
    let corpus = include_str!("../../../tree-sitter-terlan/test/corpus/syntax_contract.txt");
    let parts: Vec<_> = corpus.split("==================\n").collect();
    assert!(parts[0].trim().is_empty());
    let mut pairs = parts[1..].chunks_exact(2);
    let mut sources = std::collections::BTreeMap::new();
    for pair in &mut pairs {
        let (source, _) = pair[1].split_once("\n---\n").unwrap();
        assert!(sources.insert(pair[0].trim(), source.trim()).is_none());
    }
    assert!(pairs.remainder().is_empty());
    let grammar = validated_canonical_terlan_syntax_contract().unwrap();
    let recognizer = Recognizer::new(&grammar).unwrap();
    let mut failures = Vec::new();
    for case in manifest["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        assert!(
            grammar
                .rule(terlan_grammar::Rule::from_name(
                    case["rule"].as_str().unwrap()
                ))
                .is_some(),
            "{id}"
        );
        let source = sources.remove(id).unwrap();
        let expected = case["ebnf"].as_str().unwrap() == "accept";
        match recognizer.recognizes(OwnedRule::SyntaxSpec, source) {
            Ok(actual) if actual == expected => {}
            actual => failures.push(format!("{id}: expected {expected}, got {actual:?}")),
        }
    }
    assert!(sources.is_empty());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn annotation_keys_and_values_share_the_same_qualified_name_prefix() {
    let grammar = validated_canonical_terlan_syntax_contract().unwrap();
    let recognizer = Recognizer::new(&grammar).unwrap();
    for source in [
        "@tag{build.mode: fast}",
        "@tag{build.mode}",
        "@tag{Build.Mode: Fast}",
    ] {
        assert_eq!(
            recognizer.recognizes(OwnedRule::Annotation, source),
            Ok(true),
            "{source}"
        );
    }
    for source in ["@tag{build.mode:}", "@tag{build..mode}"] {
        assert_eq!(
            recognizer.recognizes(OwnedRule::Annotation, source),
            Ok(false),
            "{source}"
        );
    }
}

#[test]
fn canonical_expression_refactoring_preserves_source_forms() {
    let grammar = validated_canonical_terlan_syntax_contract().unwrap();
    let recognizer = Recognizer::new(&grammar).unwrap();
    for source in [
        "value as Int | other",
        "first() with second() with third()",
        "make[Int](value)",
        "?expand(value)",
        "?expand(value).field[0]",
        "items[index]",
        "markup{body}",
        "items[0] = value",
        "items[0][1] = value",
        "object.items[0] = value",
        "Math.run()",
        "std.io.Console.println(value)",
        "(x) -> x + 1",
        "value <- read(); value",
        "quote value + 1",
    ] {
        assert_eq!(
            recognizer.recognizes(OwnedRule::Expr, source),
            Ok(true),
            "{source}"
        );
    }
    for source in [
        "first(,)",
        "first() with",
        "(x) ->",
        "value <- ; value",
        "markup {body}",
        "items[0].field = value",
        "value = 1",
    ] {
        assert_eq!(
            recognizer.recognizes(OwnedRule::Expr, source),
            Ok(false),
            "{source}"
        );
    }
    for source in [
        "module sample.Main.",
        "1 + 2.",
        "value = 1; value.",
        "module sample.Main. choose(x) -> x.",
    ] {
        assert_eq!(
            recognizer.recognizes(OwnedRule::SyntaxSpec, source),
            Ok(true),
            "{source}"
        );
    }
}
