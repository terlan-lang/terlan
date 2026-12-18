//! Executable validation target for EBNF-driven parser generation.

lalrpop_util::lalrpop_mod!(pub functions);
lalrpop_util::lalrpop_mod!(pub changed);
lalrpop_util::lalrpop_mod!(pub external);
lalrpop_util::lalrpop_mod!(pub aliases);
pub mod scanner_tokens {
    include!(concat!(env!("OUT_DIR"), "/scanner_tokens.rs"));
}
#[cfg(test)]
mod scanner_test;

#[cfg(test)]
mod tests {
    use super::*;
    use terlan_grammar::tree::{NodeKind, SyntaxNode};
    use terlan_grammar::Rule;

    #[test]
    fn finite_aliases_preserve_named_nodes_without_premature_lr_reduction() {
        for (source, expected) in [
            ("x:a", Rule::External("Identifier")),
            ("x:b", Rule::External("Value")),
        ] {
            let tree = aliases::StartParser::new().parse(source).unwrap();
            assert_eq!(tree.children[0].kind, NodeKind::Rule(expected));
            assert_eq!(
                tree.children[0].children[0].kind,
                NodeKind::Rule(Rule::External("Name"))
            );
            assert_eq!((tree.children[0].start, tree.children[0].end), (0, 1));
        }
        assert!(aliases::StartParser::new().parse("x:c").is_err());
        for source in ["x.end", "x.x.end", "x.x.x.end"] {
            let tree = aliases::PathStartParser::new().parse(source).unwrap();
            assert_eq!(
                tree.children[0].kind,
                NodeKind::Rule(Rule::External("Path"))
            );
            assert_eq!(
                &source[tree.children[0].start..tree.children[0].end],
                source.strip_suffix(".end").unwrap()
            );
        }
        assert!(aliases::PathStartParser::new().parse("x.x.").is_err());
    }

    fn find<'a>(node: &'a SyntaxNode, name: Rule<'_>) -> &'a SyntaxNode {
        if matches!(node.kind, NodeKind::Rule(rule) if rule == name) {
            return node;
        }
        node.children
            .iter()
            .find_map(|child| search(child, name))
            .expect(name.as_str())
    }
    fn search<'a>(node: &'a SyntaxNode, name: Rule<'_>) -> Option<&'a SyntaxNode> {
        if matches!(node.kind, NodeKind::Rule(rule) if rule == name) {
            return Some(node);
        }
        node.children.iter().find_map(|child| search(child, name))
    }

    #[test]
    fn generated_parser_accepts_receiver_optional_parameters_and_repetition() {
        let source = "fn (x:T) f(x,y) -> x + y * 1. fn f() -> 0.";
        let tree = functions::ProgramParser::new().parse(source).unwrap();
        assert_eq!(tree.children.len(), 2);
        assert_eq!(tree.start, 0);
        assert_eq!(tree.end, source.len());
        let receiver = find(&tree, Rule::Receiver);
        assert_eq!(&source[receiver.start..receiver.end], "(x:T)");
        let sum = find(&tree, Rule::External("Sum"));
        assert_eq!(sum.children.len(), 3);
        assert_eq!(sum.children[1].kind, NodeKind::Terminal("+"));
        assert_eq!(
            sum.children[2].kind,
            NodeKind::Rule(Rule::External("Product"))
        );
        assert_eq!(sum.children[2].children[1].kind, NodeKind::Terminal("*"));
        assert!(functions::ProgramParser::new().parse("").is_ok());
    }

    #[test]
    fn generated_parser_rejects_incomplete_and_out_of_language_input() {
        for source in [
            "fn f(x,) -> x.",
            "fn f() -> x + .",
            "fn f() -> x",
            "fn f() -> z.",
        ] {
            assert!(
                functions::ProgramParser::new().parse(source).is_err(),
                "{source}"
            );
        }
    }

    #[test]
    fn changing_only_ebnf_changes_executable_parser_acceptance() {
        let multiply = "fn f() -> x * y.";
        let divide = "fn f() -> x / y.";
        assert!(functions::ProgramParser::new().parse(multiply).is_ok());
        assert!(functions::ProgramParser::new().parse(divide).is_err());
        assert!(changed::ProgramParser::new().parse(multiply).is_err());
        assert!(changed::ProgramParser::new().parse(divide).is_ok());
    }
}

pub mod lexical_fixture {
    pub mod scanner_tokens {
        include!(concat!(env!("OUT_DIR"), "/lexical_tokens.rs"));
    }
    lalrpop_util::lalrpop_mod!(pub lexical);
}
#[cfg(test)]
mod lexical_test;

pub mod canonical_fixture {
    pub mod scanner_tokens {
        include!(concat!(env!("OUT_DIR"), "/canonical_module_tokens.rs"));
    }
    lalrpop_util::lalrpop_mod!(pub canonical_module);
}

pub mod canonical_types_fixture {
    pub mod scanner_tokens {
        include!(concat!(env!("OUT_DIR"), "/canonical_types_tokens.rs"));
    }
    lalrpop_util::lalrpop_mod!(pub canonical_types);
}

/// Independent membership oracle for conformance tests, never a production parser.
pub mod ebnf_recognizer;

#[cfg(test)]
mod canonical_corpus_test;

#[cfg(feature = "canonical-program")]
pub mod canonical_program_fixture {
    pub use terlan_generated_parser::{canonical_program, scanner_tokens};
}

#[cfg(all(test, feature = "canonical-program"))]
mod canonical_program_test;
