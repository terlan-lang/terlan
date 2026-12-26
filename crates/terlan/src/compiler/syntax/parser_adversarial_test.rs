#[cfg(test)]
mod tests {
    use crate::terlan_syntax::parse_tree::Expr;
    use crate::terlan_syntax::{parse_module, parse_terlan_expr};

    #[test]
    fn formal_typed_sql_module_keeps_declaration_checks_outside_payloads() {
        let source = r#"module reports.
flags(pattern: String, enabled: Bool): Dynamic ->
    sql[Flags] {
        SELECT 'café' AS label,
            ((description LIKE ${pattern}) IS TRUE AND ${enabled}) AS matched,
            (quantity + 1) AS units
        FROM products
    }.
labels(): Dynamic -> sql[Label] { SELECT '.*.' AS label, '=> Dynamic' AS hint }.
"#;
        parse_module(source).expect("SQL rows and text must not trigger declaration diagnostics");

        let invalid = format!("{source}(self: User) Rename(): User -> self.");
        let error = parse_module(&invalid)
            .err()
            .expect("invalid receiver must still fail");
        assert_eq!(error.message, "expected lower-case method name");
        assert_eq!(error.span.start, source.len());
        assert_eq!(error.span.end, invalid.len());
    }

    #[test]
    fn formal_typed_sql_raw_macro_expr_ignores_dollar_quoted_interpolation_text() {
        let expr =
            parse_terlan_expr("sql[UserRow] {select $body$${ignored}$body$ where id = ${user.id}}")
                .expect("parse typed SQL dollar-quoted interpolation text");
        let Expr::RawMacro { interpolations, .. } = expr else {
            panic!("expected typed SQL raw macro expression");
        };

        assert_eq!(interpolations.len(), 1);
        assert!(matches!(
            &interpolations[0],
            Expr::FieldAccess { field, .. } if field == "id"
        ));
    }

    #[test]
    fn formal_typed_sql_raw_macro_expr_ignores_nested_comment_interpolation_text() {
        let expr = parse_terlan_expr(
            "sql[UserRow] {/* outer /* ${ignored} */ outer */ select ${user.id}}",
        )
        .expect("parse typed SQL nested comment interpolation text");
        let Expr::RawMacro { interpolations, .. } = expr else {
            panic!("expected typed SQL raw macro expression");
        };

        assert_eq!(interpolations.len(), 1);
    }

    #[test]
    fn formal_list_comprehension_accepts_ordered_generators() {
        let expr = parse_terlan_expr("[{Item, Other} | Item <- Items, Other <- Others]")
            .expect("multiple generators should parse");
        let Expr::ListComprehension { generators, .. } = expr else {
            panic!("expected list comprehension");
        };

        assert_eq!(generators.len(), 2);
    }

    #[test]
    fn formal_list_comprehension_rejects_generator_after_filter() {
        let error = parse_terlan_expr("[Other | Item <- Items, Item > 0, Other <- Others]")
            .expect_err("generator after filter should fail");

        assert!(error
            .message
            .contains("list comprehension generators must precede filter expressions"));
    }

    /// Verifies malformed nesting fails as a parse error without panicking.
    ///
    /// Inputs:
    /// - Expressions with mismatched delimiters and unterminated control forms.
    ///
    /// Output:
    /// - Test passes when every input returns a parser error.
    ///
    /// Transformation:
    /// - Exercises the expression parser against adversarial delimiter shapes
    ///   that commonly expose cursor or recovery bugs.
    #[test]
    fn adversarial_expr_rejects_mismatched_or_unclosed_delimiters() {
        for source in [
            "((1 + 2]",
            "case value { Some(x) -> x",
            "if { ready -> run();",
            "Vector(1, 2, 3",
            "user.display_name(",
            "html { <div>",
        ] {
            let error = parse_terlan_expr(source).expect_err(source);
            assert!(
                !error.message.trim().is_empty(),
                "empty parse error for {source:?}"
            );
        }
    }

    /// Verifies large but bounded nested expressions remain supported.
    ///
    /// Inputs:
    /// - A parenthesized expression fixture inside the parser depth budget.
    ///
    /// Output:
    /// - Test passes when parsing succeeds without stack overflow or cursor
    ///   corruption.
    ///
    /// Transformation:
    /// - Builds a generated nesting fixture large enough to exercise repeated
    ///   nested grammar reductions while keeping the test deterministic and
    ///   fast.
    #[test]
    fn adversarial_expr_accepts_guarded_balanced_parentheses_without_panic() {
        let depth = 8;
        let source = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));

        parse_terlan_expr(&source).expect("guarded balanced expression should parse");
    }

    /// Verifies excessive nesting is rejected before generated parsing.
    ///
    /// Inputs:
    /// - A parenthesized expression fixture beyond the parser depth budget.
    ///
    /// Output:
    /// - Test passes when parsing returns a diagnostic instead of overflowing
    ///   the process stack.
    ///
    /// Transformation:
    /// - Guards the release parser against generated or malicious source that
    ///   attempts to exhaust nested grammar processing.
    #[test]
    fn adversarial_expr_rejects_excessive_parentheses_without_stack_overflow() {
        let depth = 256;
        let source = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));

        let error = parse_terlan_expr(&source).expect_err("excessive nesting should fail");
        assert!(
            error.message.contains("nesting depth"),
            "unexpected nesting error: {}",
            error.message
        );
    }

    /// Verifies SQL interpolation expressions inherit parser depth guards.
    ///
    /// Inputs:
    /// - A typed SQL form containing a deeply nested Terlan interpolation.
    ///
    /// Output:
    /// - Test passes when the SQL form returns the same parser nesting
    ///   diagnostic instead of recursing through the interpolation parser.
    ///
    /// Transformation:
    /// - Exercises the raw SQL scanner boundary where SQL text hands `${...}`
    ///   source back to normal Terlan expression parsing.
    #[test]
    fn adversarial_sql_interpolation_rejects_excessive_nested_expression() {
        let depth = 256;
        let interpolation = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
        let source = format!("sql[UserRow] {{select ${{{interpolation}}}}}");

        let error = parse_terlan_expr(&source).expect_err("excessive SQL nesting should fail");
        assert!(
            error.message.contains("nesting depth"),
            "unexpected SQL nesting error: {}",
            error.message
        );
    }

    /// Verifies Unicode text does not turn into Unicode identifiers.
    ///
    /// Inputs:
    /// - A module declaration containing non-ASCII identifier characters.
    /// - A valid source string containing Unicode text.
    ///
    /// Output:
    /// - Test passes when the identifier is rejected and the string payload is
    ///   still accepted.
    ///
    /// Transformation:
    /// - Guards the language boundary where Unicode is data, while identifiers
    ///   remain predictable ASCII source names.
    #[test]
    fn adversarial_module_rejects_unicode_identifiers_but_accepts_unicode_strings() {
        let error = parse_module("module café.Main.\n")
            .expect_err("Unicode module identifiers must not parse");
        assert!(!error.message.trim().is_empty());

        parse_module(
            r#"
module unicode_string_accept.

pub hello(): String ->
    "λ🔥".
"#,
        )
        .expect("Unicode string payload should parse");
    }

    /// Verifies removed Vm source syntax remains rejected.
    ///
    /// Inputs:
    /// - Source using raw Vm send/receive and binary pattern shapes.
    ///
    /// Output:
    /// - Test passes when canonical Terlan parsing rejects each module.
    ///
    /// Transformation:
    /// - Protects the source grammar from reintroducing VM-only syntax as a
    ///   side effect of backend work.
    #[test]
    fn adversarial_module_rejects_foreign_module_syntax() {
        for source in [
            r#"
module adversarial.Send.

pub main(): Unit ->
    self() ! ok.
"#,
            r#"
module adversarial.Receive.

pub main(): Unit ->
    receive { ok -> Unit }.
"#,
            r#"
module adversarial.Binary.

pub decode(value: Binary): Int ->
    case value {
        <<SourcePort:16, Payload/binary>> -> SourcePort
    }.
"#,
        ] {
            let error = parse_module(source).expect_err("removed Vm grammar parsed");
            assert!(
                !error.message.trim().is_empty(),
                "empty parse error for {source:?}"
            );
        }
    }

    /// Verifies declaration parsing rejects duplicate-looking syntax pivots.
    ///
    /// Inputs:
    /// - Struct-like and constructor-like declarations with invalid body
    ///   delimiters or misplaced field assignments.
    ///
    /// Output:
    /// - Test passes when each source fails during parsing.
    ///
    /// Transformation:
    /// - Guards the constructor-call pivot against accepting ambiguous
    ///   declaration forms that look valid but have no canonical meaning.
    #[test]
    fn adversarial_module_rejects_ambiguous_constructor_and_struct_shapes() {
        for source in [
            r#"
module adversarial.StructAssignment.

pub struct User {
    id = 1,
    name = "Ada"
}.
"#,
            r#"
module adversarial.ConstructorBody.

pub constructor User {
    id: Int,
    name: String
}.
"#,
        ] {
            let error = parse_module(source).expect_err("ambiguous declaration parsed");
            assert!(
                !error.message.trim().is_empty(),
                "empty parse error for {source:?}"
            );
        }
    }
}
