use super::lex;
use crate::token::TokenKind;

#[test]
fn module_decl_dot_is_a_separator_not_identifier_char() {
    let src = "module mathx.\n";
    let tokens = lex(src).expect("lexer should parse module declaration");
    assert_eq!(tokens[0].text, "module");
    assert_eq!(tokens[1].text, "mathx");
    assert_eq!(tokens[2].text, ".");
    assert_eq!(tokens[3].text, "");
    assert_eq!(tokens[3].kind, TokenKind::EOF);
}

#[test]
fn doc_comments_are_distinct_tokens() {
    let src = "//! Module docs.\n/// Adds one.\nmodule mathx.\n";
    let tokens = lex(src).expect("lexer should parse doc comments");
    assert_eq!(tokens[0].kind, TokenKind::ModuleDocComment);
    assert_eq!(tokens[0].text, "Module docs.");
    assert_eq!(tokens[1].kind, TokenKind::DocComment);
    assert_eq!(tokens[1].text, "Adds one.");
}

#[test]
fn doc_block_comments_are_public_doc_tokens() {
    let src = "/**\n * Adds one.\n *\n * @param x The value.\n * @returns The incremented value.\n */\nmodule mathx.\n";
    let tokens = lex(src).expect("lexer should parse doc block comments");
    assert_eq!(tokens[0].kind, TokenKind::DocBlockComment);
    assert_eq!(
        tokens[0].text,
        "Adds one.\n\n@param x The value.\n@returns The incremented value."
    );
}

#[test]
fn line_and_block_comments_are_not_public_docs() {
    let src = "// implementation note\n/* implementation block */\nmodule mathx.\n";
    let tokens = lex(src).expect("lexer should parse implementation comments");
    assert_eq!(tokens[0].kind, TokenKind::Comment);
    assert_eq!(tokens[1].kind, TokenKind::Comment);
    assert_eq!(tokens[2].kind, TokenKind::Module);
}

#[test]
fn rejects_unterminated_doc_block_comments() {
    let errors = lex("/** missing close").expect_err("unterminated doc block");
    assert_eq!(
        errors[0].message,
        "unterminated documentation block comment"
    );
}

#[test]
fn rejects_nested_doc_block_comments() {
    let errors = lex("/** Outer /** Inner */ Outer */").expect_err("nested doc block");
    assert_eq!(
        errors[0].message,
        "nested documentation block comments are not supported"
    );
}

/// Verifies that exact inequality is tokenized as one comparison operator.
///
/// Inputs:
/// - A source fragment containing `=/=`.
///
/// Output:
/// - Test passes when the lexer emits `TokenKind::NotEqEq` for the exact
///   inequality operator.
///
/// Transformation:
/// - Runs the lexer over a short comparison expression and inspects the
///   middle token, guarding against splitting `=/=` into `=` plus `/=`.
#[test]
fn exact_inequality_is_one_token() {
    let tokens = lex("x =/= y").expect("lexer should parse exact inequality");

    assert_eq!(tokens[1].kind, TokenKind::NotEqEq);
    assert_eq!(tokens[1].text, "=/=");
}

/// Verifies that canonical inequality is tokenized as one comparison operator.
///
/// Inputs:
/// - A source fragment containing `!=`.
///
/// Output:
/// - Test passes when the lexer emits `TokenKind::NotEq` for the canonical
///   inequality operator.
///
/// Transformation:
/// - Runs the lexer over a short comparison expression and inspects the
///   middle token, guarding against treating `!` as unary syntax before `=`.
#[test]
fn canonical_inequality_is_one_token() {
    let tokens = lex("x != y").expect("lexer should parse canonical inequality");

    assert_eq!(tokens[1].kind, TokenKind::NotEq);
    assert_eq!(tokens[1].text, "!=");
}

/// Verifies that symbolic Boolean aliases are rejected.
///
/// Inputs:
/// - A source fragment containing `&&` and `||`.
///
/// Output:
/// - Test passes when both symbolic aliases fail lexing.
///
/// Transformation:
/// - Locks `and` and `or` as the only canonical Boolean operator spellings.
#[test]
fn symbolic_boolean_operators_are_rejected() {
    let and_errors = lex("a && b").expect_err("&& must be rejected");
    let or_errors = lex("a || b").expect_err("|| must be rejected");

    assert_eq!(
        and_errors[0].message,
        "symbolic Boolean operators are not supported; use `and`"
    );
    assert_eq!(
        or_errors[0].message,
        "symbolic Boolean operators are not supported; use `or`"
    );
}

#[test]
fn bitwise_shifts_coexist_with_binary_literals() {
    let tokens = lex("value << count >> 2").expect("lex shifts");
    assert_eq!(tokens[1].kind, TokenKind::ShiftLeft);
    assert_eq!(tokens[3].kind, TokenKind::ShiftRight);

    let tokens = lex("<<1>> >> 1").expect("lex binary then shift");
    assert_eq!(tokens[0].kind, TokenKind::Binary);
    assert_eq!(tokens[1].kind, TokenKind::ShiftRight);
}

/// Invalid escapes must fail before backend-specific string decoding.
#[test]
fn rejects_unsupported_string_escapes_during_lexing() {
    let errors = lex(r#""invalid \` escape""#).expect_err("unknown escape must fail lexing");

    assert_eq!(errors[0].message, "unsupported string escape");
    assert_eq!(errors[0].span.start, 9);
    assert_eq!(errors[0].span.end, 11);
}

/// Canonical JSON escapes and escaped interpolation remain source syntax.
#[test]
fn accepts_supported_string_escapes_during_lexing() {
    for source in [
        r#""quote \" slash \\ solidus \/ controls \b\f\n\r\t""#,
        r#""unicode \u0000""#,
        r#""literal \${value}""#,
    ] {
        lex(source).expect(source);
    }
}

/// Verifies scientific Float spellings remain one typed token.
#[test]
fn small_float_parity_scientific_literals_are_single_float_tokens() {
    let tokens = lex("1e3 2.5e-4 7E+8").expect("lexer should parse scientific floats");
    let numeric = tokens
        .iter()
        .filter(|token| token.kind != TokenKind::EOF)
        .map(|token| (token.kind.clone(), token.text.as_str()))
        .collect::<Vec<_>>();

    assert_eq!(
        numeric,
        vec![
            (TokenKind::Float, "1e3"),
            (TokenKind::Float, "2.5e-4"),
            (TokenKind::Float, "7E+8"),
        ]
    );
}

/// Verifies incomplete exponents cannot be absorbed into numeric values.
#[test]
fn small_float_parity_malformed_scientific_exponents_remain_trailing_source() {
    for source in ["1e", "1e+", "2.0E-"] {
        let tokens = lex(source).expect("lexer should preserve malformed trailing source");
        assert!(matches!(tokens[0].kind, TokenKind::Int | TokenKind::Float));
        assert_ne!(tokens[0].text, source);
    }
}

#[test]
fn raw_escapes_preserve_bytes_and_do_not_close_the_block() {
    for source in [r"markup{\} nested {\{} \世}", r"html {\{text\}}"] {
        let tokens = lex(source).expect(source);
        let escapes: Vec<_> = tokens
            .iter()
            .filter(|token| token.kind == TokenKind::RawEscape)
            .collect();
        assert!(!escapes.is_empty());
        for token in escapes {
            assert_eq!(&source[token.start..token.end], token.text);
        }
        assert_eq!(tokens[tokens.len() - 2].kind, TokenKind::RBrace);
    }
    for source in [
        r"\}",
        r"markup {\}}",
        r"{\}}",
        r"markup{} \}",
        r"markup{x}\{",
    ] {
        assert!(lex(source).is_err(), "raw mode leaked: {source}");
    }
    assert!(lex("markup{\\").unwrap_err()[0]
        .message
        .contains("unterminated raw escape"));
}

#[test]
fn typed_sql_payload_is_opaque_and_preserves_unicode_spans() {
    let source = "sql[List[Row]] { $tag$ } 世界 ${ignored} $tag$ /* outer /* } */ } */ ${value} }";
    let tokens = lex(source).unwrap();
    let payloads: Vec<_> = tokens
        .iter()
        .filter(|token| token.kind == TokenKind::SqlRawText)
        .collect();
    assert_eq!(payloads.len(), 1);
    let payload = payloads[0];
    assert_eq!(&source[payload.start..payload.end], payload.text);
    assert_eq!(
        payload.text,
        " $tag$ } 世界 ${ignored} $tag$ /* outer /* } */ } */ ${value} "
    );
    assert_eq!(
        tokens
            .iter()
            .filter(|token| token.kind == TokenKind::LBrace)
            .count(),
        1
    );
    assert_eq!(
        tokens
            .iter()
            .filter(|token| token.kind == TokenKind::RBrace)
            .count(),
        1
    );
    for bad in [
        "sql[Row] {$tag$ } $other$}",
        "sql[Row] { /* outer /* inner */ }",
        "sql[Row] { -- }",
        "sql[Row] { 'unterminated }",
    ] {
        assert!(lex(bad).unwrap_err()[0]
            .message
            .contains("unterminated typed SQL payload"));
    }
}
#[test]
fn editor_sql_identifier_ranges_match_compiler_unicode() {
    let header = include_str!("../../../tree-sitter-terlan/src/sql_identifier_ranges.h");
    let ranges = header
        .lines()
        .filter_map(|line| {
            let pair = line.trim().strip_prefix('{')?.strip_suffix("},")?;
            let (first, last) = pair.split_once(", ")?;
            Some((
                u32::from_str_radix(first.strip_prefix("0x")?, 16).unwrap(),
                u32::from_str_radix(last.strip_prefix("0x")?, 16).unwrap(),
            ))
        })
        .collect::<Vec<_>>();
    assert!(!ranges.is_empty());
    assert!(ranges.windows(2).all(|pair| pair[0].1 < pair[1].0));
    let table = include_str!("../../../compiler/self_host/src/self_host/SqlIdentifierRanges.terl");
    let encoded = table
        .lines()
        .filter_map(|line| line.trim().strip_prefix('"')?.strip_suffix("\","))
        .collect::<String>();
    let expected = ranges
        .iter()
        .map(|(start, end)| format!("{start:06X}{:06X}", end + 1))
        .collect::<String>();
    assert_eq!(
        encoded, expected,
        "regenerate the self-hosted SQL boundaries with sql_identifier_ranges.rs --terlan"
    );
    let mut range = 0;
    for value in 0x80..=0x10ffff {
        while range < ranges.len() && value > ranges[range].1 {
            range += 1;
        }
        let editor = range < ranges.len() && value >= ranges[range].0;
        assert_eq!(
            editor,
            char::from_u32(value).is_some_and(char::is_alphanumeric),
            "SQL identifier boundary at U+{value:04X}; regenerate sql_identifier_ranges.h"
        );
    }
}

#[test]
fn opaque_raw_characters_preserve_unicode_without_leaking_into_source() {
    let source = "markup{λ ✓}";
    let tokens = lex(source).unwrap();
    for token in tokens
        .iter()
        .filter(|token| token.kind == TokenKind::RawText)
    {
        assert_eq!(&source[token.start..token.end], token.text);
    }
    assert_eq!(
        tokens
            .iter()
            .filter(|token| token.kind == TokenKind::RawText)
            .count(),
        2
    );
    assert!(lex("λ").is_err());
    assert!(lex("markup{} λ").is_err());
}
