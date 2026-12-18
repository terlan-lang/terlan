//! Character-class rules become scanner regexes, never handwritten patterns.
use crate::lexical_fixture::{
    lexical,
    scanner_tokens::{Token, LEXICAL_RULES, TERMINALS},
};
use terlan_grammar::Rule;

fn scan_tokens<T: Copy>(
    source: &str,
    terminals: &[(&str, T)],
    lexical_rules: &[(&str, T)],
) -> Vec<Result<(usize, T, usize), String>> {
    let patterns: Vec<_> = lexical_rules
        .iter()
        .map(|(pattern, token)| {
            (
                regex::Regex::new(&format!("^(?:{pattern})")).unwrap(),
                *token,
            )
        })
        .collect();
    let lambda_openings: Vec<_> = terlan_lexer::lex(source)
        .map(|tokens| {
            let arrows = terlan_lexer::lalrpop_projection::function_body_arrow_indices(&tokens);
            terlan_lexer::lalrpop_projection::lambda_opening_indices(&tokens, &arrows)
                .into_iter()
                .map(|index| tokens[index].start)
                .collect()
        })
        .unwrap_or_default();
    let mut tokens = Vec::new();
    let mut offset = 0;
    while offset < source.len() {
        let c = source[offset..].chars().next().unwrap();
        if c.is_whitespace() {
            offset += c.len_utf8();
            continue;
        }
        if lambda_openings.contains(&offset) {
            if let Some((_, token)) = terminals
                .iter()
                .find(|(name, _)| *name == "@predicate:opening parenthesis of a lambda expression")
            {
                tokens.push(Ok((offset, *token, offset + 1)));
                offset += 1;
                continue;
            }
        }
        let rest = &source[offset..];
        if rest.starts_with(';') && rest[1..].trim_start().starts_with('}') {
            if let Some((_, token)) = terminals
                .iter()
                .find(|(name, _)| *name == "@predicate:trailing semicolon before a closing brace")
            {
                tokens.push(Ok((offset, *token, offset + 1)));
                offset += 1;
                continue;
            }
        }
        let literal = terminals
            .iter()
            .filter_map(|(name, token)| {
                if *name == "@predicate:dot immediately followed by a name or private field marker"
                {
                    return (rest.starts_with('.')
                        && rest[1..]
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '#'))
                    .then_some((1, *token));
                }
                (!name.starts_with("@predicate:")
                    && !name.starts_with("@lexical:")
                    && rest.starts_with(name))
                .then_some((name.len(), *token))
            })
            .max_by_key(|(len, _)| *len);
        let regular = patterns
            .iter()
            .filter_map(|(pattern, token)| pattern.find(rest).map(|m| (m.len(), *token)))
            .max_by_key(|(len, _)| *len);
        let chosen = match (literal, regular) {
            (Some(a), Some(b)) => Some(if a.0 >= b.0 { a } else { b }),
            (a, b) => a.or(b),
        };
        let Some((length, token)) = chosen else {
            tokens.push(Err(format!("invalid token at {offset}")));
            break;
        };
        tokens.push(Ok((offset, token, offset + length)));
        offset += length;
    }
    tokens
}

fn scan(source: &str) -> Vec<Result<(usize, Token, usize), String>> {
    scan_tokens(source, TERMINALS, LEXICAL_RULES)
}

#[test]
fn generated_annotations_distinguish_entries_from_standalone_values() {
    use crate::canonical_types_fixture::{canonical_types::AnnotationParser, scanner_tokens};
    use terlan_grammar::tree::NodeKind;
    let parse = |source: &str| {
        AnnotationParser::new().parse(scan_tokens(
            source,
            scanner_tokens::TERMINALS,
            scanner_tokens::LEXICAL_RULES,
        ))
    };
    for source in [
        "@tag{build.mode: fast}",
        "@tag{build.mode}",
        "@tag{Build.Mode: Fast}",
    ] {
        let tree = parse(source).unwrap();
        assert_eq!(tree.kind, NodeKind::Rule(Rule::Annotation));
        assert_eq!((tree.start, tree.end), (0, source.len()));
    }
    for source in ["@tag{build.mode:}", "@tag{build..mode}"] {
        assert!(parse(source).is_err(), "{source}");
    }
}

#[test]
fn canonical_types_preserve_precedence_and_qualified_names() {
    use crate::canonical_types_fixture::{canonical_types::TypeExprParser, scanner_tokens};
    use terlan_grammar::tree::NodeKind;
    let parse = |source: &str| {
        TypeExprParser::new().parse(scan_tokens(
            source,
            scanner_tokens::TERMINALS,
            scanner_tokens::LEXICAL_RULES,
        ))
    };
    for source in [
        "Int",
        "sample.Math.Value",
        "sample.inner.Math.Value",
        "Result[Int, Error]",
        "() -> Int",
        "(Int) -> (String) -> Bool",
        "(Int | Float) -> Bool",
        "{Int, [Float]}",
        "{value: Int}",
        "sample.value",
        "exists T, U. Result[T, U]",
    ] {
        let tree = parse(source).unwrap_or_else(|error| panic!("{source}: {error:?}"));
        assert_eq!((tree.start, tree.end), (0, source.len()));
    }
    let source = "exists T. (T) -> Int | Float";
    let tree = parse(source).unwrap();
    let existential = &tree.children[0];
    assert_eq!(existential.kind, NodeKind::Rule(Rule::ExistentialType));
    let body = existential.children.last().unwrap();
    assert_eq!(body.kind, NodeKind::Rule(Rule::TypeExpr));
    assert_eq!(&source[body.start..body.end], "(T) -> Int | Float");
    let arrow = &body.children[0];
    assert_eq!(arrow.kind, NodeKind::Rule(Rule::TypeArrow));
    let return_type = arrow.children.last().unwrap();
    assert_eq!(&source[return_type.start..return_type.end], "Int | Float");
    assert_eq!(
        return_type.children[0].kind,
        NodeKind::Rule(Rule::TypeUnion)
    );
    assert_eq!(return_type.children[0].children.len(), 3);
    for invalid in [
        "sample..Value",
        "Int |",
        "()",
        "(Int,) -> Bool",
        "exists . Int",
    ] {
        assert!(parse(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn canonical_cast_types_leave_union_operators_to_the_expression() {
    use crate::canonical_types_fixture::{canonical_types::CastTypePrimaryParser, scanner_tokens};
    let parse = |source: &str| {
        CastTypePrimaryParser::new().parse(scan_tokens(
            source,
            scanner_tokens::TERMINALS,
            scanner_tokens::LEXICAL_RULES,
        ))
    };
    for source in ["Int", "[Int]", "sample.Value", "Result[Int, Error]"] {
        assert!(parse(source).is_ok(), "{source}");
    }
    for source in ["Int | Float", "(Int) -> Float", "exists T. T"] {
        assert!(parse(source).is_err(), "{source}");
    }
}

#[test]
fn canonical_module_rule_executes_directly_from_the_language_ebnf() {
    use crate::canonical_fixture::{canonical_module::ModuleDeclParser, scanner_tokens};
    use terlan_grammar::tree::NodeKind;
    let parse = |source: &str| {
        ModuleDeclParser::new().parse(scan_tokens(
            source,
            scanner_tokens::TERMINALS,
            scanner_tokens::LEXICAL_RULES,
        ))
    };
    let source = "module sample.Math";
    let tree = parse(source).unwrap();
    assert_eq!(tree.kind, NodeKind::Rule(Rule::ModuleDecl));
    assert_eq!((tree.start, tree.end), (0, source.len()));
    assert_eq!(tree.children[1].kind, NodeKind::Rule(Rule::ModulePath));
    assert_eq!(
        &source[tree.children[1].start..tree.children[1].end],
        "sample.Math"
    );
    assert!(parse("module module_name.Math2").is_ok());
    for invalid in [
        "module Sample.Math",
        "module sample.",
        "module_name sample",
        "module sample..Math",
    ] {
        assert!(parse(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn lexical_rules_are_generated_from_ebnf_and_preserve_token_boundaries() {
    assert_eq!(LEXICAL_RULES.len(), 1);
    assert!(!TERMINALS.iter().any(|(name, _)| *name == "a"));
    for source in ["fn next(value) -> value + 1.", "fn f() -> 0."] {
        assert!(
            lexical::ProgramParser::new().parse(scan(source)).is_ok(),
            "{source}"
        );
    }
    assert!(lexical::ProgramParser::new()
        .parse(scan("fn z() -> 0."))
        .is_err());
}
