use super::*;

fn count(node: &SyntaxNode, name: Rule<'_>) -> usize {
    usize::from(matches!(node.kind, NodeKind::Rule(rule) if rule == name))
        + node
            .children
            .iter()
            .map(|child| count(child, name))
            .sum::<usize>()
}

#[test]
fn full_source_distinguishes_declarations_from_the_script_tail() {
    let source = "import std.io.Console.{println}. increment(value: Int): Int -> value + 1. answer = increment(41); println(answer). // end";
    let tree = parse_source(source).unwrap();
    assert_eq!(tree.kind, NodeKind::Rule(Rule::SyntaxSpec));
    assert_eq!(tree.end, source.len());
    assert_eq!(count(&tree, Rule::Declaration), 2);
    assert_eq!(count(&tree, Rule::ScriptBody), 1);
    assert_eq!(count(&tree, Rule::ScriptBinding), 1);
}

#[test]
fn contextual_declaration_boundaries_preserve_source_forms() {
    for source in [
        "module sample.Main. pub id[T](x: T): T -> x.",
        "choose(Some(x)) where x.ready() -> x; choose(None) -> 0.",
        "(mut as: Thing) write(x: Int): Unit.",
        "annotation as {}.",
        "annotation build .mode {}.",
        "machine as.",
        "target wasm with debug.browser.",
        "f(): Int -> annotation as Int.",
    ] {
        parse_source(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    }
}

#[test]
fn fragment_entries_do_not_require_eof_markers_or_reserve_contextual_names() {
    for source in [
        "1 + 2 * 3",
        "annotation as Int",
        "machine as Int",
        "(mut as Int)",
    ] {
        parse_expression(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    }
    for source in ["List[Int]", "{Int, String}", "(Int) -> String"] {
        parse_type(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    }
    let script = parse_script_body("answer = 40 + 2; answer.").unwrap();
    assert_eq!(count(&script, Rule::ScriptBinding), 1);
    let expression = parse_expression("value <- read(); value").unwrap();
    assert_eq!(count(&expression, Rule::RefutablePrefix), 1);
    assert_eq!(count(&expression, Rule::Pattern), 1);
}

#[test]
fn complete_entries_reject_trailing_and_incomplete_source() {
    for source in ["1", "1. unexpected", "f(,): Int.", "answer = ; answer."] {
        assert!(parse_source(source).is_err(), "{source}");
    }
    assert!(parse_script_body("answer = 1; answer").is_err());
    assert!(parse_expression("1.").is_err());
    assert!(parse_type("List[Int] trailing").is_err());
}

#[test]
fn script_body_uses_complete_source_grammar_with_fragment_policy() {
    for source in ["", "// empty", "module sample.Main.", "f(): Int -> 1. 2."] {
        assert!(parse_script_body(source).is_err(), "accepted {source:?}");
    }
    for source in [
        "annotation as Int.",
        "machine as Int.",
        "answer = 42; answer.",
    ] {
        let tree = parse_script_body(source).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert_eq!(tree.kind, NodeKind::Rule(Rule::ScriptBody));
    }
}

#[test]
fn contextual_configuration_names_preserve_full_script_casts() {
    for source in ["machine as Int.", "static as [Int]."] {
        let tree = parse_source(source).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert_eq!(count(&tree, Rule::ScriptBody), 1);
        assert_eq!(count(&tree, Rule::Declaration), 0);
    }
}

#[test]
fn metadata_mode_is_internal_and_preserves_opaque_configuration_bodies() {
    let source = "{ active: true; list: [one, two,]; map: {key: 1,}; }";
    let metadata = parse_metadata(source).unwrap();
    assert_eq!(metadata.kind, NodeKind::Rule(Rule::MetadataBlock));
    assert_eq!(metadata.end, source.len());
    assert!(
        parse_source(source).is_err(),
        "source must not select metadata mode"
    );
    assert!(parse_metadata("{ key: } ").is_err());
    assert!(parse_metadata("{} trailing").is_err());
    let source = "target vm { arbitrary => payload { nested } }.";
    let tree = parse_source(source).unwrap();
    assert_eq!(count(&tree, Rule::ConfigRawBlock), 1);
    assert_eq!(count(&tree, Rule::MetadataBlock), 0);
}

#[test]
fn diagnostics_preserve_byte_spans_and_hide_generated_tokens() {
    use terlan_grammar::span::Span;
    let source = "module sample.Main. f(): Int -> \"é\" + ).";
    let position = source.rfind(')').unwrap();
    let error = parse_source(source).unwrap_err();
    assert_eq!(error.span, Span::new(position, position + 1));
    assert!(error.message.starts_with("unexpected token"));
    for hidden in ["@predicate", "@lexical", "UnrecognizedToken", "T0"] {
        assert!(!error.message.contains(hidden), "{}", error.message);
    }
    for (source, message) in [
        ("module sample.Main", "expected `.` after this declaration"),
        (
            "module sample.Main. f(): Int -> 1 +",
            "unexpected end of input",
        ),
    ] {
        let error = parse_source(source).unwrap_err();
        assert_eq!(error.span, Span::new(source.len(), source.len()));
        assert!(error.message.starts_with(message), "{}", error.message);
    }
    let error = parse_expression("1 +  ").unwrap_err();
    assert_eq!(error.span, Span::new(5, 5));
    let source = r#""é\q""#;
    let position = source.find("\\q").unwrap();
    let error = parse_expression(source).unwrap_err();
    assert_eq!(error.span, Span::new(position, position + 2));
    assert_eq!(error.message, "unsupported string escape");
}

#[test]
fn refutable_pattern_diagnostics_keep_the_enclosing_source_offset() {
    use terlan_grammar::span::Span;
    let source = "module sample.Main. f(): Int -> \"é\"; x + y <- input; 1.";
    let position = source.find('+').unwrap();
    let error = parse_source(source).unwrap_err();
    assert_eq!(error.span, Span::new(position, position + 1));
    assert!(error.message.starts_with("unexpected token"));
    let source = "{key: }";
    let error = parse_metadata(source).unwrap_err();
    assert_eq!(error.span, Span::new(6, 7));
}

#[test]
fn large_flat_module_does_not_exhaust_the_thread_stack() {
    // SourceSequence is right-recursive in the grammar. Flat source must not
    // require a larger native stack when expanding embedded patterns.
    std::thread::spawn(|| {
        let mut source = String::from("module sample.Large.\n");
        for index in 0..2048 {
            source.push_str(&format!("value_{index}(): Int -> {index}.\n"));
        }
        let tree = parse_source(&source).expect("parse a large flat module");
        assert_eq!(tree.end, source.len());
        drop(tree);
    })
    .join()
    .expect("ordinary parser thread completes");
}

#[test]
fn html_blocks_keep_their_opaque_payload_in_modules() {
    let source = "module views. pub view(): Html[none] -> html { <main><h1>Hello</h1></main> }.";
    parse_source(source).unwrap_or_else(|error| panic!("{error:?}"));
}

#[test]
fn single_quoted_text_is_reserved_for_embedded_languages() {
    for source in ["'ok'", "Atom['ok']"] {
        assert!(parse_expression(source).is_err(), "{source}");
        assert!(parse_pattern(source).is_err(), "{source}");
        assert!(parse_type(source).is_err(), "{source}");
        assert!(parse_source(&format!("{source}.")).is_err(), "{source}");
    }
    for source in [
        "html { <button id='save'>Save</button> }",
        "sql[Row] {select 'ready' as status}",
        "markup{'content'}",
    ] {
        parse_expression(source).unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn raw_sql_and_unary_complement_preserve_expression_boundaries() {
    parse_expression("sql{select * from users}").expect("adjacent untyped SQL raw macro");
    assert!(parse_expression("sql {select * from users}").is_err());
    parse_expression("sql[Row] {select * from users}").expect("typed SQL raw macro");
    parse_source("module bits. pub value(input: Int): Int -> ~input | 2 ^ 3 & 4 << 1 + 1.")
        .expect("body arrow before unary complement");
}

#[test]
fn rejected_source_keeps_actionable_guidance_and_byte_spans() {
    let expression = "value = value + 1";
    let error = parse_expression(expression).unwrap_err();
    assert!(error.message.contains("plain `=` is not assignment"));
    assert_eq!((error.span.start, error.span.end), (0, expression.len()));
    parse_expression("values[index] = replacement").expect("indexed update remains valid");
    let declaration = "module example. value(): Int -> 1";
    let error = parse_source(&format!("{declaration}  // trailing comment\n")).unwrap_err();
    assert_eq!(error.message, "expected `.` after this declaration");
    assert_eq!(
        (error.span.start, error.span.end),
        (declaration.len(), declaration.len())
    );
    let error = parse_expression("<<1, 2>>").unwrap_err();
    assert!(error.message.contains("Vm binary literal syntax"));
    assert_eq!((error.span.start, error.span.end), (0, 8));
}

#[test]
fn sql_type_diagnostics_preserve_the_embedded_context() {
    let expression = "sql[Row +] { select 1 }";
    let error = parse_expression(expression).unwrap_err();
    assert!(error.message.starts_with("invalid SQL result type:"));
    assert_eq!(&expression[error.span.start..error.span.end], "+");
    let source = format!("module query. run(): Value -> {expression}.");
    assert!(parse_source(&source)
        .unwrap_err()
        .message
        .starts_with("invalid SQL result type:"));
    assert!(!parse_expression("sql[Row] {select 1} +")
        .unwrap_err()
        .message
        .starts_with("invalid SQL result type:"));
}

#[test]
fn shared_fragment_entries_preserve_trivia_and_eof_spans() {
    type Parse = fn(&str) -> Result<SyntaxNode>;
    let entries: [(Rule<'static>, &str, Parse); 3] = [
        (Rule::Expr, "value", parse_expression),
        (Rule::Pattern, "Some(value)", parse_pattern),
        (Rule::TypeExpr, "List[Int]", parse_type),
    ];
    for (rule, fragment, parse) in entries {
        let source = format!("  {fragment} /* trailing é */");
        let tree = parse(&source).unwrap();
        assert_eq!(tree.kind, NodeKind::Rule(rule));
        assert_eq!((tree.start, tree.end), (2, 2 + fragment.len()));
        for empty in ["", "  ", "/* é */"] {
            let error = parse(empty).unwrap_err();
            assert_eq!(
                (error.span.start, error.span.end),
                (empty.len(), empty.len())
            );
            assert!(!error.message.contains("@predicate"));
        }
    }
    for (source, parse) in [
        ("value + /* é */", parse_expression as Parse),
        ("Some( /* é */", parse_pattern as Parse),
        ("List[ /* é */", parse_type as Parse),
    ] {
        let error = parse(source).unwrap_err();
        assert_eq!(
            (error.span.start, error.span.end),
            (source.len(), source.len())
        );
    }
}

#[test]
fn generated_terminals_are_sorted_unique_and_resolve_to_their_tokens() {
    assert!(TERMINALS.windows(2).all(|pair| pair[0].0 < pair[1].0));
    for &(name, token) in TERMINALS {
        assert_eq!(terminal(name), Some(token));
    }
    assert_eq!(terminal(""), None);
    assert_eq!(terminal("@lexical:NotAToken"), None);
}

#[test]
fn parallel_entry_points_keep_context_and_errors_local() {
    let source = "annotation as {}.";
    let expected = parse_source(source).unwrap();
    let error = parse_expression("  1__2").unwrap_err();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                assert_eq!(parse_source(source).unwrap(), expected);
                parse_expression("annotation as Int").unwrap();
                parse_expression("value <- read(); value").unwrap();
                assert_eq!(parse_expression("  1__2").unwrap_err(), error);
            });
        }
    });
}
