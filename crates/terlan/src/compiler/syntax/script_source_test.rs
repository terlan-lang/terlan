use super::*;

#[test]
fn headerless_script_lowers_declarations_and_top_level_body_to_main() {
    let source = r#"import std.io.Console.{println}.

increment(value: Int): Int ->
    value + 1.

let answer = increment(41);
println("done").
"#;

    let module = parse_script(source, "scripts.Build").expect("parse script");

    assert_eq!(module.name, "scripts.Build");
    assert!(module.declarations.iter().any(|declaration| {
        matches!(declaration, Decl::Import(import) if import.module_name == "std.io.Console")
    }));
    assert!(module.declarations.iter().any(|declaration| {
        matches!(declaration, Decl::Function(function) if function.name == "increment")
    }));
    let Some(Decl::Function(main)) = module.declarations.iter().find(
        |declaration| matches!(declaration, Decl::Function(function) if function.name == "main"),
    ) else {
        panic!("expected synthetic main");
    };
    assert_eq!(main.name, "main");
    assert!(main.is_public);
    assert!(main.params.is_empty());
    assert_eq!(main.return_type.text, "Dynamic");
    assert_eq!(main.clauses.len(), 1);
    assert_eq!(
        main.clauses[0].span.start,
        source.find("let answer").unwrap()
    );
}

#[test]
fn script_shebang_preserves_user_expression_offsets() {
    let source = "#!/usr/bin/env terlc\nlet value = 1;\nUnit.\n";
    let module = parse_script(source, "script.Offset").expect("parse shebang script");
    let Decl::Function(main) = module.declarations.last().expect("script main") else {
        panic!("expected synthetic main");
    };

    assert_eq!(
        main.clauses[0].span.start,
        source.find("let value").unwrap()
    );
}

#[test]
fn script_rejects_explicit_main_instead_of_selecting_between_entries() {
    let source = "pub main(): Unit -> Unit.\n\nUnit.\n";
    let error = parse_script(source, "script.Duplicate").expect_err("duplicate entry must fail");

    assert!(error.message.contains("cannot define `main`"), "{error:?}");
}

#[test]
fn script_rejects_explicit_module_header() {
    let source = "module scripts.Wrong.\n\nUnit.\n";
    let error = parse_script(source, "scripts.Right").expect_err("module header must fail");

    assert!(
        error.message.contains("cannot declare `module`"),
        "{error:?}"
    );
}

#[test]
fn script_requires_a_top_level_executable_expression() {
    let source = "helper(): Unit -> Unit.\n";
    let error = parse_script(source, "script.Empty").expect_err("bodyless script must fail");

    assert!(error
        .message
        .contains("missing its top-level executable expression"));
}

#[test]
fn ordinary_modules_keep_rejecting_headerless_script_source() {
    let source = "let value = 1;\nUnit.\n";

    assert!(parse_module(source).is_err());
}

#[test]
fn script_allows_top_level_binding_without_let() {
    let source = "answer = 40 + 2;\nanswer.\n";
    let module = parse_script(source, "script.Binding").expect("parse implicit script binding");
    let Decl::Function(main) = module.declarations.last().expect("script main") else {
        panic!("expected synthetic main");
    };

    let Expr::Let { bindings, body, .. } = &main.clauses[0].body else {
        panic!("expected script binding to lower as immutable let");
    };
    assert!(matches!(bindings[0].pattern, Pattern::Var(ref name) if name == "answer"));
    assert!(matches!(body.as_deref(), Some(Expr::Var(name)) if name == "answer"));
}

#[test]
fn script_final_expression_remains_the_entrypoint_result() {
    let source = "40 + 2.\n";
    let module = parse_script(source, "script.Result").expect("parse result script");
    let Decl::Function(main) = module.declarations.last().expect("script main") else {
        panic!("expected synthetic main");
    };

    assert_eq!(main.return_type.text, "Dynamic");
    assert!(matches!(main.clauses[0].body, Expr::BinaryOp { .. }));
}

#[test]
fn script_inline_assertion_guards_the_remaining_top_level_sequence() {
    let source = "value = 42;\nassert_equal(value, 42);\nvalue.\n";
    let module = parse_script(source, "script.Assert").expect("parse inline assertion");
    let Some(Decl::Function(main)) = module.declarations.iter().find(
        |declaration| matches!(declaration, Decl::Function(function) if function.name == "main"),
    ) else {
        panic!("expected synthetic main");
    };
    let Expr::Let { body, .. } = &main.clauses[0].body else {
        panic!("expected leading implicit binding");
    };

    let Some(Expr::Sequence(sequence)) = body.as_deref() else {
        panic!("expected one assertion check followed by its shared tail");
    };
    assert!(matches!(sequence.first(), Some(Expr::If { .. })));
    assert!(module.declarations.iter().any(|declaration| {
        matches!(declaration, Decl::Import(import) if import.module_name == "std.test.Test")
    }));
}

/// Sequential assertion lowering must retain each statement only once.
#[test]
fn script_assertion_sequence_has_linear_failure_and_success_nodes() {
    for count in [1, 8, 32] {
        let source = format!("{}42.\n", "assert(true);\n".repeat(count));
        let module = parse_script(&source, "script.Linear").expect("parse linear assertions");
        let main = module
            .declarations
            .iter()
            .find_map(|declaration| match declaration {
                Decl::Function(function) if function.name == "main" => Some(function),
                _ => None,
            })
            .expect("script main");
        let tree = format!("{:?}", main.clauses[0].body);
        assert_eq!(tree.matches("__script_fail").count(), count);
        assert_eq!(tree.matches("Int(42)").count(), 1);
    }
}

#[test]
fn repository_scripts_use_the_production_parser_in_both_modes() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut directories = [
        "compiler",
        "scripts",
        "docs",
        "crates/terlan/tests/fixtures",
    ]
    .map(|path| root.join(path))
    .to_vec();
    let mut count = 0;
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "terls")
            {
                let source = std::fs::read_to_string(&path).unwrap();
                for parse in [parse_script, parse_script_for_format] {
                    let module = parse(&source, "script.Validation")
                        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                    assert_eq!(module.name, "script.Validation");
                }
                count += 1;
            }
        }
    }
    assert!(count >= 40, "script corpus unexpectedly small");
}

/// A shebang, comments and non-ASCII text must not shift assertion sites.
#[test]
fn script_assertions_retain_original_scalar_columns_and_skip_value_positions() {
    let source = "#!/usr/bin/env terlc\n// assert(false)\nlet x = \"λ\"; assert_true(true);\n  assert_false(false);\nUnit.\n";
    let script = parse_script(source, "script.Locations").unwrap();
    let Decl::Function(main) = script.declarations.last().unwrap() else {
        panic!("expected script entry");
    };
    let Expr::Let { body, .. } = &main.clauses[0].body else {
        panic!("expected script binding");
    };
    let Some(Expr::Sequence(statements)) = body.as_deref() else {
        panic!("expected script statements");
    };
    for (statement, site) in statements.iter().zip([
        "3:14: assertion failed: assert_true",
        "4:3: assertion failed: assert_false",
    ]) {
        let Expr::If { clauses } = statement else {
            panic!("expected an assertion guard");
        };
        let Expr::Sequence(failure) = &clauses[1].body else {
            panic!("expected a diagnostic followed by actor failure");
        };
        let Expr::Call { args, .. } = &failure[0] else {
            panic!("expected a diagnostic");
        };
        assert!(
            matches!(&args[..], [Expr::Binary(text)] if text == &format!("\"script.Locations:{site}\""))
        );
    }
    assert_eq!(statements.len(), 3);
    for unguarded in [
        parse_script_for_format(source, "script.Locations").unwrap(),
        parse_script("let x = assert(false); x.", "script.Value").unwrap(),
    ] {
        assert!(!unguarded.declarations.iter().any(|decl| matches!(decl,
            Decl::Import(import) if import.module_name == "std.io.Console"
        )));
    }
}

/// Verify the guarded statement and its shared tail directly, independently
/// of the debug spelling of the generated imports.
#[test]
fn script_equality_guard_retains_operands_and_the_original_tail() {
    let module = parse_script("assert_equal(1, 1); true.", "script.Validation").unwrap();
    let Some(Decl::Function(main)) = module.declarations.last() else {
        panic!("expected script entry");
    };
    let Expr::Sequence(statements) = &main.clauses[0].body else {
        panic!("expected a guarded sequence");
    };
    let [Expr::If { clauses }, Expr::Var(tail)] = statements.as_slice() else {
        panic!("expected a single check before the tail");
    };
    assert_eq!(tail, "true");
    assert_eq!(clauses.len(), 2);
    assert!(
        matches!(&clauses[0].condition, Expr::Call { callee, args, .. }
        if matches!(callee.as_ref(), Expr::Var(name) if name == "assert_equal")
            && matches!(args.as_slice(), [Expr::Int(1), Expr::Int(1)]))
    );
    let Expr::Sequence(failure) = &clauses[1].body else {
        panic!("expected assertion failure");
    };
    assert!(matches!(failure.last(), Some(Expr::Call { callee, .. })
        if matches!(callee.as_ref(), Expr::Var(name) if name == "__script_fail")));
}

#[test]
fn script_helpers_guard_discarded_branches_and_preserve_boolean_values() {
    let source = r#"predicate(x: Bool): Bool -> assert(x).
check(x: Bool): Int ->
    let flag = assert(false);
    (if { x -> assert_true(x); _ -> Unit };
     case x { true -> Unit; false -> assert_false(x) };
     if { assert(flag) -> 1; _ -> 2 }).
check(false).
"#;
    use super::super::lalrpop_syntax::{LalrpopSyntaxNode as Node, LalrpopSyntaxNodeKind as Kind};
    let mut script =
        super::super::lalrpop_boundary::parse_script_syntax(source, "script.Branches").unwrap();
    script_assertions::guard(source, &mut script);
    fn diagnostics<'a>(node: &'a Node, messages: &mut Vec<&'a str>) {
        if node.kind == Kind::String {
            messages.push(node.text.as_deref().unwrap());
        }
        for child in &node.children {
            diagnostics(child, messages);
        }
    }
    let mut messages = vec![];
    diagnostics(&script.root, &mut messages);
    assert_eq!(
        messages,
        [
            "\"script.Branches:4:16: assertion failed: assert_true\"",
            "\"script.Branches:5:38: assertion failed: assert_false\"",
        ]
    );
}
