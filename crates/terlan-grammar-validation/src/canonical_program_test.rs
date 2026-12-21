//! Executes the complete declaration parser generated from the canonical EBNF.
//! Includes both explicit boundary tokens and shared-lexer source projection.
//! These checks do not yet establish full AST or compiler acceptance parity.
use crate::canonical_program_fixture::{
    canonical_program::SyntaxSpecParser,
    scanner_tokens::{Token, LEXICAL_RULES, TERMINALS},
};
use terlan_grammar::tree::{NodeKind, SyntaxNode};
use terlan_grammar::OwnedRule;
use terlan_grammar::Rule;

fn find<'a>(node: &'a SyntaxNode, rule: Rule<'_>) -> Option<&'a SyntaxNode> {
    if matches!(node.kind, NodeKind::Rule(name) if name == rule) {
        return Some(node);
    }
    node.children.iter().find_map(|child| find(child, rule))
}

#[test]
fn full_generated_program_preserves_declarations_and_spans() {
    let source = "module sample.Main. identity(value: Value): Value -> value.";
    let parts = [
        ("module", "module"),
        ("sample", "@lexical:LowerIdent"),
        (
            ".",
            "@predicate:dot immediately followed by a name or private field marker",
        ),
        ("Main", "@lexical:UpperIdent"),
        (".", "."),
        ("identity", "@lexical:LowerIdent"),
        ("(", "("),
        ("value", "@lexical:LowerIdent"),
        (":", ":"),
        ("Value", "@lexical:UpperIdent"),
        (")", ")"),
        (":", ":"),
        ("Value", "@lexical:UpperIdent"),
        (
            "->",
            "@predicate:arrow starting a typed function or constructor body",
        ),
        ("value", "@lexical:LowerIdent"),
        (".", "."),
    ];
    let mut offset = 0;
    let mut tokens: Vec<Result<(usize, Token, usize), String>> = parts
        .into_iter()
        .map(|(text, name)| {
            let start = offset + source[offset..].find(text).unwrap();
            offset = start + text.len();
            let token = TERMINALS
                .iter()
                .find(|(label, _)| *label == name)
                .expect(name)
                .1;
            Ok((start, token, offset))
        })
        .collect();
    let start = source.find("identity").unwrap();
    let marker = TERMINALS
        .iter()
        .find(|(name, _)| *name == "@predicate:start of a named callable declaration")
        .unwrap()
        .1;
    tokens.insert(5, Ok((start, marker, start)));
    tokens.push(eof(source));
    let tree = SyntaxSpecParser::new().parse(tokens.clone()).unwrap();
    assert_eq!(tree.kind, NodeKind::Rule(Rule::SyntaxSpec));
    assert_eq!(count(&tree, Rule::Declaration), 2);
    assert_eq!((tree.start, tree.end), (0, source.len()));
    let function = find(&tree, Rule::TypedFunction).unwrap();
    assert_eq!(
        &source[function.start..function.end],
        "identity(value: Value): Value -> value"
    );
    assert!(find(function, Rule::FixedParam).is_some());
    tokens.remove(tokens.len() - 2).unwrap(); // Remove the declaration period, retaining EOF.
    assert!(SyntaxSpecParser::new().parse(tokens).is_err());
}

#[test]
fn source_end_keeps_its_grammar_spelling_through_generated_parser_and_json() {
    let source = "module sample.Main. // trailing comment\n";
    let tree = SyntaxSpecParser::new()
        .parse(source_tokens(source).unwrap())
        .unwrap();
    let end = find(&tree, Rule::Eof).expect("parsed EOF production");
    assert_eq!((end.start, end.end), (source.len(), source.len()));
    let NodeKind::Rule(rule) = end.kind else {
        unreachable!()
    };
    let json = serde_json::to_string(&OwnedRule::from_name(rule.as_str())).unwrap();
    assert_eq!(json, r#""EOF""#);
    assert_eq!(
        serde_json::from_str::<OwnedRule>(&json).unwrap(),
        OwnedRule::Eof
    );
}

type ParserToken = Result<(usize, Token, usize), String>;

fn source_tokens(source: &str) -> Result<Vec<ParserToken>, String> {
    let terminals: Vec<_> = TERMINALS.iter().map(|(name, _)| *name).collect();
    let mut projected = {
        let lexical_rules: Vec<_> = LEXICAL_RULES
            .iter()
            .map(|(pattern, token)| {
                (
                    TERMINALS
                        .iter()
                        .find(|(_, candidate)| candidate == token)
                        .unwrap()
                        .0,
                    *pattern,
                )
            })
            .collect();
        terlan_lexer::ebnf_projection::project(source, &terminals, &lexical_rules)
            .map_err(|error| error.to_string())?
    }
    .into_iter()
    .map(|token| {
        let projected = TERMINALS
            .iter()
            .find(|(name, _)| *name == token.terminal)
            .ok_or_else(|| {
                format!(
                    "unsupported scanner token {:?} at {}",
                    token.terminal, token.start
                )
            })?
            .1;
        Ok(Ok((token.start, projected, token.end)))
    })
    .collect::<Result<Vec<_>, String>>()?;
    projected.push(eof(source));
    Ok(projected)
}
fn eof(source: &str) -> Result<(usize, Token, usize), String> {
    let token = TERMINALS
        .iter()
        .find(|(name, _)| *name == "@predicate:end of input after optional whitespace and comments")
        .unwrap()
        .1;
    Ok((source.len(), token, source.len()))
}

fn count(node: &SyntaxNode, name: Rule<'_>) -> usize {
    usize::from(matches!(node.kind, NodeKind::Rule(rule) if rule == name))
        + node
            .children
            .iter()
            .map(|child| count(child, name))
            .sum::<usize>()
}

#[test]
fn generated_program_accepts_real_lexer_tokens_and_preserves_byte_spans() {
    for source in [
        "module sample.Main. identity(value: Value): Value -> value.",
        "// λ comment\nmodule sample.Main.\nidentity(value: Value): Value -> value.",
        "module sample.Main. identity(value: Value): Value -> (other: Value) -> other.",
        "module sample.Main. identity(value: Value): Value -> value.next().",
    ] {
        let tree = SyntaxSpecParser::new()
            .parse(source_tokens(source).unwrap())
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
        assert_eq!(tree.kind, NodeKind::Rule(Rule::SyntaxSpec));
        let function = find(&tree, Rule::TypedFunction).unwrap();
        assert!(source[function.start..function.end].starts_with("identity("));
        assert_eq!(tree.end, source.len());
    }
    assert!(SyntaxSpecParser::new()
        .parse(source_tokens("module sample.Main. identity(value: Value): Value -> value").unwrap())
        .is_err());
    assert!(source_tokens("module sample.Main. \"unterminated").is_err());
}

#[test]
fn generated_program_matches_real_source_declaration_corpus() {
    let grammar =
        terlan_grammar::syntax_contract::validated_canonical_terlan_syntax_contract().unwrap();
    let recognizer = crate::ebnf_recognizer::Recognizer::new(&grammar).unwrap();
    let corpus = include_str!("../../../tree-sitter-terlan/test/corpus/syntax_contract.txt");
    let parts: Vec<_> = corpus.split("==================\n").collect();
    let mut failures = Vec::new();
    let mut checked = 0;
    for pair in parts[1..].chunks_exact(2) {
        let (source, _) = pair[1].split_once("\n---\n").unwrap();
        let source = source.trim();
        let expected = recognizer
            .recognizes(OwnedRule::SyntaxSpec, source)
            .unwrap();
        checked += 1;
        let result = source_tokens(source).and_then(|tokens| {
            SyntaxSpecParser::new()
                .parse(tokens)
                .map_err(|error| format!("{error:?}"))
        });
        if result.is_ok() != expected {
            failures.push(format!(
                "{}: expected acceptance {expected}, got {:?}",
                pair[0].trim(),
                result.err()
            ));
        }
    }
    assert!(checked > 10, "only {checked} declaration cases");
    assert!(
        failures.is_empty(),
        "{checked} declaration cases; {} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn collapsed_source_payloads_preserve_exact_byte_extents() {
    for (body, rule, expected) in [
        (
            "markup{ λ {nested} \\} }",
            Rule::RawText,
            " λ {nested} \\} ",
        ),
        ("markup{}", Rule::RawText, ""),
        (
            "sql[Row]{select $$ } ${ignored} $$, ${value}}",
            Rule::SqlRawText,
            "select $$ } ${ignored} $$, ${value}",
        ),
        ("[x | x <- values]", Rule::RefutablePrefix, "x <-"),
    ] {
        let source = format!("module sample.Main. probe(): Value -> {body}.");
        let tree = SyntaxSpecParser::new()
            .parse(source_tokens(&source).unwrap())
            .unwrap();
        let payload = find(&tree, rule).unwrap();
        assert_eq!(&source[payload.start..payload.end], expected, "{rule}");
    }
}

#[test]
fn grouped_imports_and_ignored_bindings_match_real_source_tokens() {
    for source in [
        "module sample.Main. import std.core.{Error, Option, Result}.",
        "module sample.Main. import std.core. /* selector */ {Error}.",
        "module sample.Main. import std.core.{*}.",
        "module sample.Main. identity(_value: Value): Value -> _value.",
        "module sample.Main. identity(__value: Value): Value -> __value.",
        "module sample.Main. identity(_Value: Value): Value -> _Value.",
    ] {
        SyntaxSpecParser::new()
            .parse(source_tokens(source).unwrap())
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn named_tuple_types_and_when_function_bodies_accept_real_source() {
    for source in [
        "module sample.Main. type Change[T] = {Atom[\"change\"], kind: ChangeKind, value: T}.",
        "module sample.Main. make(value: Value): Value -> Some(value).",
        "module sample.Main. make(): Value -> None.",
        "module sample.Main. probe(value: Value): Value -> if { value == 0 -> 1; _ -> 2 }.",
        "module sample.Main. probe(value: Value): Value -> when { Ok(item) <- read(value) } else { _ -> None }; item.",
    ] {
        SyntaxSpecParser::new().parse(source_tokens(source).unwrap())
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn booleans_and_function_type_parameters_use_shared_source_projection() {
    for source in [
        "module sample.Main. truth(): Bool -> true.",
        "module sample.Main. negated(value: Bool): Bool -> case value { true -> false; false -> true }.",
        "module sample.Main. apply(value: Value, cb: (Value) -> Result): Result -> cb(value).",
        "module sample.Main. fold(initial: Value, cb: (Value, Item) -> Value): Value -> initial.",
    ] {
        SyntaxSpecParser::new().parse(source_tokens(source).unwrap())
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn implementation_target_and_explicit_receiver_keep_separate_spans() {
    for (contract, target) in [
        ("Validate", "Interval"),
        ("Convert[String]", "Box[Item]"),
        ("Stream[State, Input, Output, Failure]", "Model"),
    ] {
        let source = format!(
            "module sample.Main. pub impl {contract} for {target} {{ (value: {target}) check(): Bool -> true. }}."
        );
        let tree = SyntaxSpecParser::new()
            .parse(source_tokens(&source).unwrap())
            .unwrap();
        let implementation = find(&tree, Rule::TraitImplDecl).unwrap();
        let reference = find(implementation, Rule::TraitImplRef).unwrap();
        let receiver = find(implementation, Rule::ReceiverType).unwrap();
        assert_eq!(&source[reference.start..reference.end], contract);
        assert_eq!(&source[receiver.start..receiver.end], target);
        let owner = implementation
            .children
            .iter()
            .find(|node| node.kind == NodeKind::Rule(Rule::TypeExpr))
            .expect("implementation target");
        assert_eq!(&source[owner.start..owner.end], target);
        assert!(reference.end <= owner.start && owner.end <= receiver.start);
    }
}

#[test]
fn trait_members_and_implementations_match_production_declaration_forms() {
    for source in [
        "module sample.Main. trait Sample[T] { const SIZE: Int. (value: T) get(): T. }.",
        "module sample.Main. trait Sample[T] { create(): T }.",
        "module sample.Main. impl Sample[Value] for Value { (value: Value) get(): Value -> value. }.",
        "module sample.Main. impl Sample[Value] for Value { create(value: Value): Value -> value. const SIZE: Int = 1. }.",
        "module sample.Main. impl Sample[Value].",
        "module sample.Main. make(): std.core.Option[Value] -> None.",
        "module sample.Main. impl not Sample[Value].",
    ] {
        SyntaxSpecParser::new().parse(source_tokens(source).unwrap())
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
    let missing_period = "module sample.Main. impl Sample[Value] for Value { (value: Value) get(): Value -> value }.";
    assert!(SyntaxSpecParser::new()
        .parse(source_tokens(missing_period).unwrap())
        .is_err());
}

#[test]
fn contextual_names_remain_valid_in_binding_and_member_positions() {
    for source in [
        "module sample.Main. @compiler.intrinsic make(): Value -> native.",
        "module sample.Main. probe(target: Value): Value -> let shape = target; shape.",
        "module sample.Main. struct Fields { target: Value, method: Value }.",
        "module sample.Main. probe(value: Value): Value -> value.method().",
        "module sample.Main. method(value: Value): Value -> value.",
        "module std.template.Main.",
    ] {
        SyntaxSpecParser::new()
            .parse(source_tokens(source).unwrap())
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn annotation_schema_and_uses_share_ordinary_metadata_syntax() {
    for source in [
        "module sample.Main. annotation docs.example { applies_to: function; name: String { required: true }; }. @docs.example{name: \"sorting\"} run(): Int -> 1.",
        "module sample.Main. annotation audit{applies_to: [function, method]; label: String}. @audit{label: \"example\"} run(): Int -> 1.",
    ] {
        SyntaxSpecParser::new().parse(source_tokens(source).unwrap())
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn bodyless_intrinsic_receiver_declaration_has_no_dummy_expression() {
    let source = "module sample.Main. @compiler.intrinsic pub (list: List[T]) iterator(): std.collections.Iterator[T].";
    let tree = SyntaxSpecParser::new()
        .parse(source_tokens(source).unwrap())
        .unwrap();
    let method = find(&tree, Rule::MethodFunction).unwrap();
    assert_eq!(
        &source[method.start..method.end],
        "iterator(): std.collections.Iterator[T]"
    );
    assert!(find(method, Rule::FunctionBodyArrow).is_none());
    assert!(find(method, Rule::Expr).is_none());
}

#[test]
fn private_fields_and_general_receivers_match_production() {
    for source in [
        "module sample.Main. make(value: Int): Length -> Length {#amount: value, #unit: Px}.",
        "module sample.Main. make(value: Int): Value -> {#amount: value}.",
        "module sample.Main. pub (Left: Bool) equal(Right: Bool): Bool -> Left == Right.",
        "module sample.Main. pub (target: Pool | Connection) query(): Value.",
    ] {
        SyntaxSpecParser::new()
            .parse(source_tokens(source).unwrap())
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn retired_native_configuration_is_not_a_declaration() {
    for source in [
        "module sample.Main. native provider { adapter: \"example\" }.",
        "module sample.Main. native core module NativeArray {}",
    ] {
        let accepted =
            source_tokens(source).is_ok_and(|tokens| SyntaxSpecParser::new().parse(tokens).is_ok());
        assert!(!accepted, "accepted retired declaration: {source}");
    }
}

#[test]
fn retired_record_suffixes_are_rejected() {
    for expression in ["value#Point.x", "value#Point{x = 1}", "value#Point{x: 1}"] {
        let source = format!("module sample.Main. read(value: Point): Int -> {expression}.");
        assert!(!source_tokens(&source)
            .is_ok_and(|tokens| SyntaxSpecParser::new().parse(tokens).is_ok()));
    }
}

#[test]
fn expression_sequences_preserve_clause_and_lambda_boundaries() {
    for source in [
        "module sample.Main. run(): Int -> first(); second(); 3.",
        "module sample.Main. run(): Int -> let value = 1; use(value); value.",
        "module sample.Main. run(): Int -> if { true -> first(); 1; _ -> second(); 2; }.",
        "module sample.Main. run(): Int -> case value { First -> (first(); 1); _ -> 2; }.",
        "module sample.Main. run(): Int -> apply((value) -> first(value); second(value)).",
        "module sample.Main. run(): Int -> apply((value) -> let item = value; first(item); second(item)).",
    ] {
        SyntaxSpecParser::new().parse(source_tokens(source).unwrap())
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn qualified_types_and_atom_patterns_match_source_forms() {
    for source in [
        "module sample.Main. render(value: std.template.Template.Html): Template.Html -> value.",
        "module sample.Main. type Response = {Atom[\"respond\"], value: Int}. run(value: Response): Int -> case value { {Atom[\"respond\"], response} -> response }.",
        "module sample.Main. type Value = Atom[Int].",
    ] {
        SyntaxSpecParser::new().parse(source_tokens(source).unwrap())
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    }
}

#[test]
fn lowered_ebnf_expressions_preserve_precedence_sequences_and_spans() {
    use terlan_syntax_lowering::lower_expression;
    use terlan_syntax_types::lalrpop_syntax::LalrpopSyntaxNodeKind as Kind;
    let source = "module sample.Main. value(): Int -> 1 + 2 * 3; (4 - 5).";
    let tree = SyntaxSpecParser::new()
        .parse(source_tokens(source).unwrap())
        .unwrap();
    let expression = find(&tree, Rule::Expr).unwrap();
    let lowered = lower_expression(source, expression).unwrap();
    assert_eq!(lowered.kind, Kind::Sequence);
    assert_eq!(lowered.children.len(), 2);
    let sum = &lowered.children[0];
    assert_eq!(sum.kind, Kind::Binary);
    assert_eq!(sum.text.as_deref(), Some("+"));
    assert_eq!(sum.children[1].text.as_deref(), Some("*"));
    assert_eq!(&source[sum.span.start..sum.span.end], "1 + 2 * 3");
    assert_eq!(lowered.children[1].kind, Kind::Group);
    assert_eq!(lowered.children[1].children[0].text.as_deref(), Some("-"));
    for (expression, kind, length) in [
        ("[1, 2]", Kind::List, 2),
        ("{1, true}", Kind::Tuple, 2),
        ("#[1, 2, 3]", Kind::Array, 3),
    ] {
        let source = format!("module sample.Main. value(): Value -> {expression}.");
        let tree = SyntaxSpecParser::new()
            .parse(source_tokens(&source).unwrap())
            .unwrap();
        let lowered = lower_expression(&source, find(&tree, Rule::Expr).unwrap()).unwrap();
        assert_eq!(lowered.kind, kind);
        assert_eq!(lowered.children.len(), length);
    }
}

#[test]
fn unknown_cst_rules_fail_without_source_reparsing() {
    // A syntactically valid source fragment must not make an unrecognized CST
    // node succeed by falling back to a source parser.
    let source = "f(name = 1)";
    let node = SyntaxNode::rule(
        Rule::External("UnknownExpressionRule"),
        0,
        source.len(),
        vec![],
    );
    let error = terlan_syntax_lowering::lower_expression(source, &node).unwrap_err();
    assert_eq!(error.rule, "UnknownExpressionRule");
    assert_eq!((error.start, error.end), (0, source.len()));
}

#[test]
fn lowered_postfix_chains_preserve_receiver_arguments_and_spans() {
    use terlan_syntax_types::lalrpop_syntax::LalrpopSyntaxNodeKind as Kind;
    let source = "module sample.Main. value(): Int -> items[1 + 2].read(4, 5).#value.";
    let tree = SyntaxSpecParser::new()
        .parse(source_tokens(source).unwrap())
        .unwrap();
    let lowered =
        terlan_syntax_lowering::lower_expression(source, find(&tree, Rule::Expr).unwrap()).unwrap();
    assert_eq!(lowered.kind, Kind::FieldAccess);
    assert_eq!(lowered.text.as_deref(), Some("#value"));
    assert_eq!(
        &source[lowered.span.start..lowered.span.end],
        "items[1 + 2].read(4, 5).#value"
    );
    let call = &lowered.children[0];
    assert_eq!(call.kind, Kind::Call);
    assert_eq!(call.children.len(), 3);
    assert_eq!(call.children[1].text.as_deref(), Some("4"));
    assert_eq!(call.children[2].text.as_deref(), Some("5"));
    let receiver = &call.children[0];
    assert_eq!(receiver.kind, Kind::FieldAccess);
    assert_eq!(receiver.text.as_deref(), Some("read"));
    assert_eq!(receiver.children[0].kind, Kind::Index);
    assert_eq!(receiver.children[0].children[1].text.as_deref(), Some("+"));
}

#[test]
fn generic_calls_and_casts_preserve_type_arguments() {
    use terlan_syntax_types::lalrpop_syntax::LalrpopSyntaxNodeKind as Kind;
    let source = "module sample.Main. value(): Int -> convert[Map[String, Int]](value) as [Int].";
    let tree = SyntaxSpecParser::new()
        .parse(source_tokens(source).unwrap())
        .unwrap();
    let node =
        terlan_syntax_lowering::lower_expression(source, find(&tree, Rule::Expr).unwrap()).unwrap();
    assert_eq!(node.kind, Kind::Cast);
    assert_eq!(node.children[1].kind, Kind::TypeList);
    assert_eq!(node.children[1].children[0].text.as_deref(), Some("Int"));
    let call = &node.children[0];
    assert_eq!(call.kind, Kind::Call);
    assert_eq!(call.text.as_deref(), Some("generic:1"));
    assert_eq!(call.children.len(), 3);
    assert_eq!(call.children[1].children.len(), 2);
    assert_eq!(call.children[1].text.as_deref(), Some("Map[String, Int]"));
    assert_eq!(call.children[2].text.as_deref(), Some("value"));
}

#[test]
fn converted_control_flow_preserves_bindings_guards_and_sequences() {
    use terlan_syntax_types::lalrpop_syntax::LalrpopSyntaxNodeKind as Kind;
    let source = "module sample.Main. value(): Int -> let {x, _} = pair; case x { Some(y) where y > 0 -> if { true -> first(); y; _ -> 0 }; _ -> 0 }.";
    let tree = SyntaxSpecParser::new()
        .parse(source_tokens(source).unwrap())
        .unwrap();
    let node =
        terlan_syntax_lowering::lower_expression(source, find(&tree, Rule::Expr).unwrap()).unwrap();
    assert_eq!(node.kind, Kind::Let);
    assert_eq!(node.children[0].kind, Kind::PatternTuple);
    assert_eq!(node.children[0].children[1].text.as_deref(), Some("_"));
    let case = &node.children[2];
    assert_eq!(case.kind, Kind::Case);
    assert_eq!(case.children.len(), 3);
    let clause = &case.children[1];
    assert_eq!(clause.text.as_deref(), Some("patterns:1;guard:true"));
    assert_eq!(clause.children[0].kind, Kind::PatternConstructor);
    assert_eq!(clause.children[1].text.as_deref(), Some(">"));
    let conditional = &clause.children[2];
    assert_eq!(conditional.kind, Kind::If);
    assert_eq!(conditional.children[0].children[1].kind, Kind::Sequence);
    assert_eq!(
        conditional.children[1].children[0].text.as_deref(),
        Some("_")
    );
}

#[test]
fn typed_lambda_keeps_recognized_type_structure() {
    use terlan_syntax_types::lalrpop_syntax::LalrpopSyntaxNodeKind as Kind;
    let source = "module sample.Main. value(): Value -> (items: List[Int]) -> items.";
    let tree = SyntaxSpecParser::new()
        .parse(source_tokens(source).unwrap())
        .unwrap();
    let node =
        terlan_syntax_lowering::lower_expression(source, find(&tree, Rule::Expr).unwrap()).unwrap();
    assert_eq!(node.kind, Kind::Lambda);
    let parameter = &node.children[0];
    assert_eq!(parameter.text.as_deref(), Some("items"));
    assert_eq!(parameter.children[0].kind, Kind::Type);
    assert_eq!(parameter.children[0].text.as_deref(), Some("List[Int]"));
    assert_eq!(
        parameter.children[0].children[0].text.as_deref(),
        Some("Int")
    );
}

#[test]
fn structured_refutable_bindings_preserve_patterns_and_continuations() {
    use terlan_syntax_types::lalrpop_syntax::LalrpopSyntaxNodeKind as Kind;
    for expression in [
        "Some(value) <- input; value",
        "when { Some(value) <- input; Ok(next) <- read(value) } else { None -> 0; Err(reason) -> 1 }; next",
        "(input) -> when { Some(value) <- input } else { None -> 0 }; value",
    ] {
        let source = format!("module sample.Main. value(): Int -> {expression}.");
        let tree = terlan_source_parser::parse_source(&source).unwrap();
        let prefix = find(&tree, Rule::RefutablePrefix).unwrap();
        assert_eq!(prefix.children[0].kind, NodeKind::Rule(Rule::Pattern));
        assert_eq!(prefix.children[1].kind, NodeKind::Terminal("<-"));
        assert_eq!(&source[prefix.children[1].start..prefix.children[1].end], "<-");
        let node = terlan_syntax_lowering::lower_expression(&source, find(&tree, Rule::Expr).unwrap()).unwrap();
        let refutable = if node.kind == Kind::Lambda { node.children.last().unwrap() } else { &node };
        assert_eq!(refutable.kind, Kind::Refutable);
        assert_eq!(refutable.children[0].kind, Kind::Refutable);
        let pattern = &refutable.children[0].children[0];
        assert_eq!(pattern.kind, Kind::PatternConstructor);
        assert_eq!(pattern.text.as_deref(), Some("Some"));
        assert_eq!(pattern.children[0].text.as_deref(), Some("value"));
        assert_eq!(refutable.children.last().unwrap().kind, Kind::Binding);
    }
}

#[test]
fn clause_binding_continuations_preserve_nested_callback_lambdas() {
    for binding in [
        "let value = input;",
        "let value = let next = input; next;",
        "let value = when { Ok(next) <- read(input) } else { _ -> None }; next;",
        "Ok(value) <- read(input);",
        "when { Ok(value) <- read(input) } else { _ -> None };",
    ] {
        for owner in ["case input", "try read(input)", "if"] {
            let source = format!("module sample.Main. factory(): Value -> (input) -> {owner} {{ (true) -> {binding} apply[Int](value, (item) -> item); (false) -> None }}.");
            let tree = terlan_source_parser::parse_source(&source)
                .unwrap_or_else(|error| panic!("{source}: {error:?}"));
            let expression = find(&tree, Rule::Expr).unwrap();
            terlan_syntax_lowering::lower_expression(&source, expression)
                .unwrap_or_else(|error| panic!("{source}: {error:?}"));
        }
    }
}

#[test]
fn refutable_islands_fail_closed_and_keep_utf8_byte_spans() {
    let source = "module sample.Main. value(): Int -> Atom[\"é\"] <- input; 1.";
    let tree = terlan_source_parser::parse_source(source).unwrap();
    let prefix = find(&tree, Rule::RefutablePrefix).unwrap();
    let pattern = terlan_syntax_lowering::lower_pattern(source, &prefix.children[0]).unwrap();
    assert_eq!(&source[pattern.span.start..pattern.span.end], "Atom[\"é\"]");
    for pattern in ["x + y", "Some(", "x; y"] {
        assert!(
            terlan_source_parser::parse_pattern(pattern).is_err(),
            "accepted {pattern}"
        );
    }
    assert!(terlan_source_parser::parse_source(
        "module sample.Main. value(): Int -> x + y <- input; 1."
    )
    .is_err());
}

#[test]
fn keyed_patterns_and_comprehensions_keep_structured_patterns() {
    use terlan_syntax_types::lalrpop_syntax::LalrpopSyntaxNodeKind as Kind;
    let source =
        "module sample.Main. value(): Value -> [x | Point {#x: Some(x)} <- values, x > 0].";
    let tree = terlan_source_parser::parse_source(source).unwrap();
    let node =
        terlan_syntax_lowering::lower_expression(source, find(&tree, Rule::Expr).unwrap()).unwrap();
    assert_eq!(node.kind, Kind::ListComprehension);
    assert_eq!(node.children.len(), 3);
    let generator = &node.children[1];
    assert_eq!(generator.kind, Kind::Generator);
    let pattern = &generator.children[0];
    assert_eq!(pattern.kind, Kind::PatternConstructor);
    assert_eq!(pattern.text.as_deref(), Some("Point"));
    assert_eq!(pattern.children[0].text.as_deref(), Some("#x"));
    assert_eq!(
        pattern.children[0].children[0].kind,
        Kind::PatternConstructor
    );
    assert_eq!(node.children[2].text.as_deref(), Some(">"));
    let source = "{key: Some(value), #other: _}";
    let tree = terlan_source_parser::parse_pattern(source).unwrap();
    let node = terlan_syntax_lowering::lower_pattern(source, &tree).unwrap();
    assert_eq!(node.kind, Kind::PatternMap);
    assert_eq!(node.children[1].text.as_deref(), Some("#other"));
}

#[test]
fn atoms_and_macro_forms_keep_payloads_and_spans() {
    use terlan_syntax_types::lalrpop_syntax::LalrpopSyntaxNodeKind as Kind;
    for (expression, kind, text) in [
        ("Atom[\"ready\"]", Kind::AtomLiteral, Some("\"ready\"")),
        ("?expand", Kind::MacroCall, Some("expand")),
        ("unquote(value)", Kind::Unquote, None),
        (
            "sql[Int] {SELECT 1}",
            Kind::RawMacro,
            Some("sql[Int] {SELECT 1}"),
        ),
        ("html {<div>value</div>}", Kind::RawMacro, Some("html")),
    ] {
        let source = format!("module sample.Main. value(): Value -> {expression}.");
        let tree = terlan_source_parser::parse_source(&source).unwrap();
        let node =
            terlan_syntax_lowering::lower_expression(&source, find(&tree, Rule::Expr).unwrap())
                .unwrap();
        assert_eq!(node.kind, kind);
        assert_eq!(node.text.as_deref(), text);
        assert_eq!(&source[node.span.start..node.span.end], expression);
    }
}

#[test]
fn complete_callable_modules_convert_without_reparsing() {
    for source in [
        "module sample.Main. identity(value: Int): Int -> value.",
        "module sample.Main. pub type Value[T] = {T, Int}.",
        "module sample.Main. pub opaque type Handle[T].",
        "module sample.Main. pub struct Point[T] {#x: T, count: Int = 0}.",
        "module sample.Main. type Status: Int = Ok = 0 | Failed = 1.",
        "module sample.Main. constructor Value { (value: Int): Int -> value }.",
        "module sample.Main. pub trait Equal[T] { (value: T) equals(other: T): Bool. const Default: Bool = true }.",
        "module sample.Main. trait Equal[T] extends Base[T] { @compiler.intrinsic{symbol: \"equal\"} equal(left: T, right: T): Bool }.",
        "module sample.Main. impl Equal[Int].",
        "module sample.Main. impl Equal[Int] for Int { (value: Int) equals(other: Int): Bool -> value == other. const Default: Bool = true. }.",
        "module sample.Main. template Card from \"card.html\" {title: String, count: Int = 0}.",
        "module sample.Main. identity[T => {value: Int}](value: T): T -> value.",
        "module sample.Main. identity[T => std.core.Equal[T]](value: T): T -> value.",
        "module sample.Main. pub const Limit: Int = 4. pub const twice(value: Int): Int -> value * 2.",
        "module sample.Main. pub identity[T](value: T): T -> value.",
        "module sample.Main. pub (mut values: List[Int]) replace(index: Int, value: Int = 0): Int -> value.",
        "module sample.Main. @compiler.native{symbol: \"identity\"} pub identity(value: Int): Int.",
        "module sample.Main. @docs{label: \"hello\"; tags: [first, second]; options: {required: true}} identity(value: Int): Int -> value.",
        "module sample.Main. import std.collections.List. identity(value: List[Int]): List[Int] -> value.",
    ] {
        let tree = terlan_source_parser::parse_source(source).unwrap();
        let actual = terlan_syntax_lowering::lower_module(source, &tree).unwrap();
        assert_eq!(actual.children[0].text.as_deref(), Some("sample.Main"));
        assert!(actual.children.len() >= 2, "module must retain its declarations: {source}");
    }
}

#[test]
fn std_module_conversion_on_default_test_stack() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for path in [
        "std/collections/List.terl",
        "std/collections/Enumerable.terl",
        "std/collections/Index.terl",
        "std/js/Record.terl",
        "std/template/TemplateInterpolationBackendTest.terl",
    ] {
        let source = std::fs::read_to_string(root.join(path)).unwrap();
        eprintln!("{path}: recognize");
        let tree = terlan_source_parser::parse_source(&source).unwrap();
        eprintln!("{path}: convert");
        let node = terlan_syntax_lowering::lower_module(&source, &tree).unwrap();
        eprintln!("{path}: drop");
        drop(node);
        drop(tree);
    }
}

#[test]
fn full_source_module_policy_preserves_leading_imports_and_header_spans() {
    use terlan_syntax_types::lalrpop_syntax::LalrpopSyntaxNodeKind as Kind;
    for source in [
        "import std.collections.List. module sample.Main.",
        "import std.collections.List.\nimport std.vm.Process.\n\nmodule sample.Main.",
    ] {
        let tree = terlan_source_parser::parse_source(source).unwrap();
        let module = terlan_syntax_lowering::lower_module(source, &tree).unwrap();
        let (header, imports) = module.children.split_first().unwrap();
        assert_eq!(header.kind, Kind::ModuleDeclaration);
        assert_eq!(
            &source[header.span.start..header.span.end],
            "module sample.Main."
        );
        let expected = source[..header.span.start]
            .trim()
            .lines()
            .collect::<Vec<_>>();
        let actual = imports
            .iter()
            .map(|import| {
                assert_eq!(import.kind, Kind::ImportDeclaration);
                &source[import.span.start..import.span.end]
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }
}

#[test]
fn full_source_module_policy_rejects_scripts_and_misplaced_module_headers() {
    for source in [
        "value = 1; value.",
        "module sample.Main. value = 1; value.",
        "import std.collections.List.",
        "value(): Int -> 1. module sample.Main.",
        "import std.collections.List. type Item. module sample.Main.",
        "import std.collections.List. module sample.Main. module sample.Other.",
        "module sample.Main. module sample.Other.",
        "",
    ] {
        let tree = terlan_source_parser::parse_source(source).unwrap();
        assert!(
            terlan_syntax_lowering::lower_module(source, &tree).is_err(),
            "{source}"
        );
    }
}

#[test]
fn long_let_sequence_converts_without_recursive_continuations() {
    use terlan_syntax_types::lalrpop_syntax::LalrpopSyntaxNodeKind as Kind;
    std::thread::spawn(|| {
        let mut source = String::from("module sample.Main. value(): Int -> ");
        let mut starts = Vec::new();
        for index in 0..256 {
            starts.push(source.len());
            source.push_str(&format!("let value_{index} = {index}; "));
        }
        source.push_str("255.");
        let tree = SyntaxSpecParser::new()
            .parse(source_tokens(&source).unwrap())
            .unwrap();
        let lowered =
            terlan_syntax_lowering::lower_expression(&source, find(&tree, Rule::Expr).unwrap())
                .unwrap();
        let mut node = &lowered;
        for (index, start) in starts.into_iter().enumerate() {
            assert_eq!(node.kind, Kind::Let);
            assert_eq!(node.span.start, start);
            assert_eq!(
                node.children[1].text.as_deref(),
                Some(index.to_string().as_str())
            );
            node = &node.children[2];
        }
        assert_eq!(node.text.as_deref(), Some("255"));
    })
    .join()
    .expect("ordinary conversion thread completes");
}
