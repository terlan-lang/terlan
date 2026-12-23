use crate::{lalrpop_projection::function_body_arrow_indices, lex};

#[test]
fn when_body_arrow_is_distinct_from_its_failure_clause_arrow() {
    let source =
        "probe(value: Value): Value -> when { Ok(item) <- read(value) } else { _ -> None }; item.";
    let tokens = lex(source).unwrap();
    let arrows = function_body_arrow_indices(&tokens);
    assert_eq!(arrows.len(), 1);
    assert_eq!(tokens[arrows[0]].start, source.find("-> when").unwrap());
}

#[test]
fn uppercase_bodies_do_not_consume_function_type_arrows() {
    for source in [
        "make(): Value -> Some(value).",
        "make(): Value -> None.",
        "factory(): (Value) -> Value -> None.",
    ] {
        let tokens = lex(source).unwrap();
        let arrows = function_body_arrow_indices(&tokens);
        assert_eq!(arrows.len(), 1, "{source}");
        assert_eq!(tokens[arrows[0]].start, source.rfind("->").unwrap());
    }
}

#[test]
fn qualified_return_types_do_not_clear_the_pending_body_arrow() {
    for source in [
        "make(): std.core.Option[Value] -> None.",
        "compare(left: Value): std.core.Ordering.Comparison -> case left { _ -> Eq }.",
    ] {
        let tokens = lex(source).unwrap();
        let arrows = function_body_arrow_indices(&tokens);
        assert_eq!(arrows.len(), 1, "{source}");
        assert_eq!(tokens[arrows[0]].start, source.find("->").unwrap());
    }
}

#[test]
fn metadata_braces_are_not_collapsed_as_raw_macros() {
    for source in [
        "@audit{label: \"example\"}",
        "@docs.example{label: \"example\"}",
        "annotation audit{label: String}",
    ] {
        let tokens = lex(source).unwrap();
        assert!(
            (0..tokens.len()).all(|index| crate::lalrpop_projection::expression_raw_macro_end(
                &tokens, index
            )
            .is_none()),
            "{source}"
        );
    }
    let tokens = lex("markup{content}").unwrap();
    assert!(crate::lalrpop_projection::expression_raw_macro_end(&tokens, 0).is_some());
}

#[test]
fn grouped_case_patterns_leave_body_lambdas_intact() {
    for source in [
        "case input { (Some(value)) -> (item) -> item }",
        "case module.value { (Some(value)) -> (item) -> item }",
        "case read(input) { (Some(value)) -> (item) -> item }",
        "try read(input) { (Some(value)) -> (item) -> item }",
    ] {
        let tokens = lex(source).unwrap();
        let openings = crate::lalrpop_projection::lambda_opening_indices(&tokens, &[]);
        assert_eq!(openings.len(), 1, "{source}");
        assert_eq!(
            tokens[openings[0]].start,
            source.find("(item)").unwrap(),
            "{source}"
        );
    }
}

#[test]
fn binding_continuations_do_not_turn_callbacks_into_clause_patterns() {
    for binding in [
        "let value = input;",
        "let first = input; let value = first;",
        "let value = let next = input; next;",
        "let value = when { Ok(next) <- read(input) } else { _ -> None }; next;",
        "Ok(value) <- read(input);",
        "when { Ok(value) <- read(input) } else { _ -> None };",
        "when { Ok(first) <- read(input) } else { _ -> None }; let value = first;",
    ] {
        for owner in ["case input", "try read(input)", "if"] {
            let source = format!("{owner} {{ (true) -> {binding} apply[Int](value, (item) -> item); (false) -> None }}");
            let tokens = lex(&source).unwrap();
            let openings = crate::lalrpop_projection::lambda_opening_indices(&tokens, &[]);
            assert_eq!(openings.len(), 1, "{source}");
            assert_eq!(
                tokens[openings[0]].start,
                source.find("(item)").unwrap(),
                "{source}"
            );
        }
    }
}

#[test]
fn previous_declaration_clause_does_not_hide_impl_body_lambdas() {
    for body in [
        "if { true -> Unit }",
        "case value { _ -> Unit }",
        "try read() { _ -> Unit }",
    ] {
        let source = format!("check(): Unit -> {body}.\npub impl Handler[Feed] for Feed {{ (source: Feed) endpoint(): Endpoint -> producer(() -> None). }}.");
        let tokens = lex(&source).unwrap();
        let arrows = function_body_arrow_indices(&tokens);
        let openings = crate::lalrpop_projection::lambda_opening_indices(&tokens, &arrows);
        assert_eq!(openings.len(), 1, "{source}");
        assert_eq!(
            tokens[openings[0]].start,
            source.find("() -> None").unwrap(),
            "{source}"
        );
    }
}

#[test]
fn previous_declaration_clause_does_not_hide_sequenced_impl_lambdas() {
    for body in [
        "if { true -> Unit }",
        "case value { _ -> Unit }",
        "try read() { _ -> Unit }",
    ] {
        let source = format!("check(): Unit -> {body}.\npub impl Handler[Feed] for Feed {{ (source: Feed) endpoint(): Endpoint -> let ready = true; producer(() -> None). }}.");
        let tokens = lex(&source).unwrap();
        let arrows = function_body_arrow_indices(&tokens);
        let openings = crate::lalrpop_projection::lambda_opening_indices(&tokens, &arrows);
        assert_eq!(openings.len(), 1, "{source}");
        assert_eq!(
            tokens[openings[0]].start,
            source.find("() -> None").unwrap(),
            "{source}"
        );
    }
}

#[test]
fn nullary_callback_after_refutable_binding_stays_in_the_if_body() {
    let source = r#"collect[A](items: List[A]): Unit ->
    if {
        not items.is_empty() ->
            when { [item | rest] <- items } else { _ -> Unit };
            let actor = fork[A](item, () -> apply_one[A](item));
            finish(actor, rest);
        (fallback) -> Unit
    }."#;
    let tokens = lex(source).unwrap();
    let arrows = function_body_arrow_indices(&tokens);
    let openings = crate::lalrpop_projection::lambda_opening_indices(&tokens, &arrows);
    assert_eq!(openings.len(), 1);
    assert_eq!(
        tokens[openings[0]].start,
        source.find("() -> apply_one").unwrap()
    );
}

#[test]
fn returned_record_fields_cannot_introduce_declaration_arrows() {
    for body in [
        "{read: (x: Int) -> x + amount}",
        "{name: label(), read: (x: Int) -> x + amount}",
        "{name: label(), read: () -> amount}",
        "Wrapper { read: (x: Int) -> x + amount }",
    ] {
        let source = format!("make(amount: Int) /* signature */ : Callback -> {body}.");
        let tokens = lex(&source).unwrap();
        let arrows = function_body_arrow_indices(&tokens);
        assert_eq!(arrows.len(), 1, "{source}");
        assert_eq!(tokens[arrows[0]].start, source.find("->").unwrap());
        let openings = crate::lalrpop_projection::lambda_opening_indices(&tokens, &arrows);
        assert_eq!(openings.len(), 1, "{source}");
        assert_eq!(tokens[openings[0]].start, source.rfind('(').unwrap());
    }
}

#[test]
fn sql_payloads_keep_their_kind_even_when_the_text_is_a_keyword() {
    for payload in ["true", "_", "Int", "html", "", "select '}'"] {
        let source = format!("sql[Int] {{{payload}}}");
        let tokens = lex(&source).unwrap();
        let projected = crate::token_projection::project(&tokens).unwrap();
        let raw = &projected[5];
        assert_eq!(raw.terminal, "sql-raw-text", "{source}");
        assert_eq!(&source[raw.span.start..raw.span.end], payload);

        let ebnf = crate::ebnf_projection::project(
            &source,
            &["sql", "_", "true", "html"],
            &[("@lexical:UpperIdent", "[A-Z][a-z]+")],
        )
        .unwrap();
        let body = &ebnf[5];
        assert!(
            body.terminal.starts_with("@predicate:SQL payload"),
            "{source}"
        );
        assert_eq!(&source[body.start..body.end], payload);
    }
}

#[test]
fn prepared_lexical_rules_preserve_grammar_specific_matches_and_spans() {
    use crate::ebnf_projection::{project_with_rules, LexicalRules};

    let lower = "@lexical:LowerIdent";
    let first = LexicalRules::compile([(lower, "alpha")]).unwrap();
    let second = LexicalRules::compile([(lower, "beta")]).unwrap();
    let source = "  alpha";
    let project = |rules: &LexicalRules<'_>| project_with_rules(source, rules, |_| false);
    assert_eq!(project(&first).unwrap()[0].terminal, lower);
    assert_eq!(
        project(&second).unwrap_err().span,
        crate::span::Span::new(2, 7)
    );
    assert!(LexicalRules::compile([(lower, "(")]).is_err());
    assert_eq!(project(&first).unwrap()[0].terminal, lower);
}
