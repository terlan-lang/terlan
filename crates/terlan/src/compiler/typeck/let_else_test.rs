use super::test_support::check_syntax_output;
use super::*;
use crate::terlan_hir::resolve_syntax_module_output;
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::DiagSeverity;

const RESULT_DECL: &str = "pub type Ok[T] = {Atom[\"ok\"], value: T}.\n\
                           pub type Err[E] = {Atom[\"error\"], reason: E}.\n\
                           pub type Result[T, E] = Ok[T] | Err[E].\n";

fn result_source(body: &str) -> String {
    format!(
        "module let_else_typecheck.\n{RESULT_DECL}\n\
         pub resolve(first: Result[Int, String], second: Result[Int, String]): Result[Int, String] ->\n\
             {body}.\n"
    )
}

#[test]
fn bare_propagation_maps_distinct_success_types() {
    for function in [
        "pub map(input: Result[Int, String]): Result[Bool, String] -> Ok(value) <- input; Ok(value > 0).",
        "pub map[A, B, E](input: Result[A, E], convert: (A) -> B): Result[B, E] -> Ok(value) <- input; Ok(convert(value)).",
        "pub map(input: Result[Bool, String]): Result[Bool, String] -> Ok(true) <- input; Ok(false).",
    ] {
        let diagnostics = check_syntax_output(&format!(
            "module propagation.Mapping.\n{RESULT_DECL}\n{function}\n"
        ));
        assert!(diagnostics.is_empty(), "{function}: {diagnostics:?}");
    }
}

#[test]
fn bare_propagation_maps_option_payload_types() {
    let diagnostics = check_syntax_output(
        "module propagation.OptionMapping.\n\
         pub type Some[T] = {Atom[\"some\"], value: T}.\n\
         pub type None = Atom[\"none\"].\n\
         pub type Option[T] = Some[T] | None.\n\
         pub map(input: Option[Int]): Option[Bool] -> Some(value) <- input; Some(value > 0).\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn bare_propagation_narrows_grouped_bindings_independently() {
    for body in [
        "Ok(left) <- first; Ok(right) <- second; Ok(left > 0 and right != \"\")",
        "when { Ok(left) <- first; Ok(right) <- second } else { failure -> failure }; Ok(left > 0 and right != \"\")",
    ] {
        let diagnostics = check_syntax_output(&format!(
            "module propagation.Group.\n{RESULT_DECL}\n\
             pub map(first: Result[Int, String], second: Result[String, String]): Result[Bool, String] -> {body}.\n"
        ));
        assert!(diagnostics.is_empty(), "{body}: {diagnostics:?}");
    }
}

#[test]
fn bare_propagation_preserves_restricted_success_payloads() {
    for (input, pattern) in [
        ("Int", "Ok(0)"),
        ("String", "Ok(\"keep\")"),
        ("{Int, Int}", "Ok({0, _})"),
        ("List[Int]", "Ok([])"),
        ("List[Int]", "Ok([head | tail])"),
    ] {
        let diagnostics = check_syntax_output(&format!(
            "module propagation.Restricted.\n{RESULT_DECL}\n\
             pub map(input: Result[{input}, String]): Result[Bool, String] -> {pattern} <- input; Ok(true).\n"
        ));
        assert!(
            diagnostics
                .iter()
                .any(|d| matches!(d.severity, DiagSeverity::Error)),
            "unmatched {input} success values must not disappear: {pattern}: {diagnostics:?}"
        );
    }
}

#[test]
fn bare_propagation_preserves_guarded_success_values() {
    let diagnostics = check_syntax_output(&format!(
        "module propagation.Guarded.\n{RESULT_DECL}\n\
         shape Positive(value) = Ok(value) where value > 0.\n\
         pub map(input: Result[Int, String]): Result[Bool, String] -> Positive(value) <- input; Ok(value > 0).\n"
    ));
    assert!(
        diagnostics
            .iter()
            .any(|d| matches!(d.severity, DiagSeverity::Error)),
        "{diagnostics:?}"
    );
}

#[test]
fn bare_propagation_omits_unreachable_failure_types() {
    let diagnostics = check_syntax_output(
        "module propagation.Irrefutable.\n\
         pub map(input: Int): Bool -> value <- input; value > 0.\n\
         pub pair(input: {Int, Int}): Bool -> {left, right} <- input; left > right.\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn bare_propagation_rejects_incompatible_error_types() {
    let diagnostics = check_syntax_output(&format!(
        "module propagation.ErrorMismatch.\n{RESULT_DECL}\n\
         pub map(input: Result[Int, String]): Result[Bool, Int] -> Ok(value) <- input; Ok(value > 0).\n"
    ));
    assert!(
        diagnostics
            .iter()
            .any(|d| matches!(d.severity, DiagSeverity::Error)),
        "{diagnostics:?}"
    );
}

#[test]
fn irrefutable_product_let_destructuring_typechecks() {
    let source = "module product_let_typecheck.\n\
                  pub add(pair: {Int, Int}): Int ->\n\
                      let {left, right} = pair;\n\
                      left + right.\n";
    let diagnostics = check_syntax_output(source);

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| !matches!(diagnostic.severity, DiagSeverity::Error)),
        "diagnostics: {diagnostics:?}"
    );
}

#[test]
fn product_let_preserves_optional_payloads_in_both_branch_orders() {
    for branches in [
        "keep -> {Some(run), 1}; true -> {None, 0}",
        "keep -> {None, 0}; true -> {Some(run), 1}",
    ] {
        let source = format!(
            r#"module products.Optional.
            pub type Some[T] = {{Atom["some"], value: T}}.
            pub type None = Atom["none"].
            pub type Option[T] = Some[T] | None.
            struct Entry {{ id: Int }}.
            pub read(last: Option[Entry], keep: Bool): Int ->
                let {{prior, count}} = case last {{
                    None -> {{None, 0}};
                    Some(run) -> if {{ {branches} }}
                }};
                case prior {{ Some(entry) -> entry.id; None -> count }}.
        "#
        );
        let diagnostics = check_syntax_output(&source);
        assert!(diagnostics.is_empty(), "{branches}: {diagnostics:?}");
    }
}

#[test]
fn pattern_bindings_cannot_discard_incompatible_alternatives() {
    for ty in ["{Int, Int} | {String, Int}", "{String, Int} | {Int, Int}"] {
        let source = format!(
            "module products.Mixed.
            pub first(pair: {ty}): Int -> let {{value, _}} = pair; value."
        );
        let diagnostics = check_syntax_output(&source);
        assert!(
            diagnostics
                .iter()
                .any(|d| matches!(d.severity, DiagSeverity::Error)),
            "{ty}: {diagnostics:?}"
        );
    }
    for ty in ["Some[Int] | Some[String]", "Some[String] | Some[Int]"] {
        let source = format!(
            r#"module products.Payload.
            pub type Some[T] = {{Atom["some"], value: T}}.
            pub first(value: {ty}): Int -> case value {{ Some(item) -> item }}."#
        );
        let diagnostics = check_syntax_output(&source);
        assert!(
            diagnostics
                .iter()
                .any(|d| matches!(d.severity, DiagSeverity::Error)),
            "{ty}: {diagnostics:?}"
        );
    }
}

#[test]
fn grouped_let_else_typechecks_success_and_fallback_paths() {
    let source = result_source(
        "when {\n\
             Ok(left) <- first;\n\
             Ok(right) <- second\n\
         } else {\n\
             Err(reason) -> Err(reason)\n\
         };\n\
         Ok(left + right)",
    );
    let diagnostics = check_syntax_output(&source);

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| !matches!(diagnostic.severity, DiagSeverity::Error)),
        "diagnostics: {diagnostics:?}"
    );
}

#[test]
fn grouped_let_else_does_not_expose_success_bindings_to_fallback() {
    let source = result_source(
        "when {\n\
             Ok(left) <- first;\n\
             Ok(right) <- second\n\
         } else {\n\
             Err(_) -> Ok(left)\n\
         };\n\
         Ok(left + right)",
    );
    let diagnostics = check_syntax_output(&source);

    assert!(
        diagnostics.iter().any(|diagnostic| {
            matches!(diagnostic.severity, DiagSeverity::Error)
                && diagnostic
                    .message
                    .contains("refutable fallback cannot reference success binding `left`")
        }),
        "diagnostics: {diagnostics:?}"
    );
}

#[test]
fn grouped_let_else_boolean_literal_pattern_is_not_a_success_binding() {
    let source = "module let_else_bool_literal.\n\
                  pub type Ok[T] = {Atom[\"ok\"], value: T}.\n\
                  pub type Err[E] = {Atom[\"error\"], reason: E}.\n\
                  pub type Result[T, E] = Ok[T] | Err[E].\n\
                  pub rejects_false(input: Result[Bool, String]): Bool ->\n\
                      when {\n\
                          Ok(false) <- input\n\
                      } else {\n\
                          _ -> false\n\
                      };\n\
                      true.\n";
    let diagnostics = check_syntax_output(source);

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| !matches!(diagnostic.severity, DiagSeverity::Error)),
        "diagnostics: {diagnostics:?}"
    );
}

#[test]
fn grouped_let_else_lowers_left_to_right_to_nested_cases() {
    let source = result_source(
        "when {\n\
             Ok(left) <- first;\n\
             Ok(right) <- second\n\
         } else {\n\
             Err(reason) -> Err(reason)\n\
         };\n\
         Ok(left + right)",
    );
    let module = parse_module_as_syntax_output(&source).expect("parse let else source");
    let resolved = resolve_syntax_module_output(&module).module;
    let core = lower_syntax_module_output_to_core(&module, &resolved);
    let function = core
        .functions
        .iter()
        .find(|function| function.name == "resolve")
        .expect("resolve function");
    let Some(CoreExpr::Case { scrutinee, clauses }) = &function.clauses[0].body.core_expr else {
        panic!(
            "expected outer case: {:?}",
            function.clauses[0].body.core_expr
        );
    };

    assert_eq!(scrutinee.as_ref(), &CoreExpr::Var("first".to_string()));
    assert_eq!(clauses.len(), 2);
    let CoreExpr::Case {
        scrutinee,
        clauses: nested_clauses,
    } = &clauses[0].body
    else {
        panic!("expected nested success case: {:?}", clauses[0].body);
    };
    assert_eq!(scrutinee.as_ref(), &CoreExpr::Var("second".to_string()));
    assert_eq!(nested_clauses.len(), 2);
    assert_eq!(clauses[1], nested_clauses[1]);
}

#[test]
fn guarded_fallback_is_not_treated_as_exhaustive() {
    let source = result_source(
        "when {\n\
             Ok(left) <- first\n\
         } else {\n\
             Err(reason) where reason == \"retry\" -> Err(reason)\n\
         };\n\
         Ok(left)",
    );
    let diagnostics = check_syntax_output(&source);

    assert!(
        diagnostics.iter().any(|diagnostic| {
            matches!(diagnostic.severity, DiagSeverity::Error)
                && diagnostic
                    .message
                    .contains("non-exhaustive case expression")
        }),
        "diagnostics: {diagnostics:?}"
    );
}

#[test]
fn guarded_shape_grouped_let_typechecks_and_lowers_success_guards() {
    let source = "module guarded_shape_grouped_let.\n\
                  shape Positive(value) = value where value > 0.\n\
                  pub add(left: Int, right: Int): Int ->\n\
                      when {\n\
                          Positive(first) <- left;\n\
                          Positive(second) <- right\n\
                      } else {\n\
                          _ -> 0\n\
                      };\n\
                      first + second.\n";
    let diagnostics = check_syntax_output(source);
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| !matches!(diagnostic.severity, DiagSeverity::Error)),
        "diagnostics: {diagnostics:?}"
    );

    let module = parse_module_as_syntax_output(source).expect("parse guarded grouped let");
    let resolved = resolve_syntax_module_output(&module).module;
    let core = lower_syntax_module_output_to_core(&module, &resolved);
    let function = core
        .functions
        .iter()
        .find(|function| function.name == "add")
        .expect("add function");
    let Some(CoreExpr::Case { clauses, .. }) = &function.clauses[0].body.core_expr else {
        panic!("expected outer case");
    };
    assert!(clauses[0].guard.is_some());
    let CoreExpr::Case {
        clauses: nested_clauses,
        ..
    } = &clauses[0].body
    else {
        panic!("expected nested case");
    };
    assert!(nested_clauses[0].guard.is_some());
}

#[test]
fn single_let_without_else_propagates_mismatch_and_typechecks() {
    let source = result_source(
        " Ok(left) <- first;\n\
          Ok(right) <- second;\n\
         Ok(left + right)",
    );
    let diagnostics = check_syntax_output(&source);

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| !matches!(diagnostic.severity, DiagSeverity::Error)),
        "diagnostics: {diagnostics:?}"
    );
}

#[test]
fn single_let_without_else_rejects_type_mismatched_propagation() {
    let source = "module let_else_without_else_mismatch.\n\
                  pub type Ok[T] = {Atom[\"ok\"], value: T}.\n\
                  pub type Err[E] = {Atom[\"error\"], reason: E}.\n\
                  pub type Result[T, E] = Ok[T] | Err[E].\n\
                  pub unwrap(first: Result[Int, String]): Int ->\n\
                       Ok(left) <- first;\n\
                      left.\n";
    let diagnostics = check_syntax_output(source);

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic.severity, DiagSeverity::Error)),
        "expected a type error when the implicitly-propagated Err(..) value \
         cannot unify with the declared Int return type, diagnostics: {diagnostics:?}"
    );
}

#[test]
fn discard_refutable_binding_is_exhaustive_sequencing() {
    let source = "module discard_refutable_binding.\n\
                  pub sequence(value: Int): Bool ->\n\
                      _ <- value;\n\
                      true.\n";
    let diagnostics = check_syntax_output(source);
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| !matches!(diagnostic.severity, DiagSeverity::Error)),
        "diagnostics: {diagnostics:?}"
    );

    let module = parse_module_as_syntax_output(source).expect("parse discard sequencing");
    let resolved = resolve_syntax_module_output(&module).module;
    let core = lower_syntax_module_output_to_core(&module, &resolved);
    let function = core
        .functions
        .iter()
        .find(|function| function.name == "sequence")
        .expect("sequence function");
    let Some(CoreExpr::Let { bindings, body }) = &function.clauses[0].body.core_expr else {
        panic!("expected internal sequencing binding");
    };
    assert!(matches!(bindings[0].pattern, CorePattern::Wildcard));
    assert_eq!(body.as_ref(), &CoreExpr::Var("true".to_string()));
}

#[test]
fn single_let_without_else_lowers_to_two_clause_case_with_identity_fallback() {
    let source = result_source(" Ok(left) <- first;\n     Ok(left)");
    let module = parse_module_as_syntax_output(&source).expect("parse let without else");
    let resolved = resolve_syntax_module_output(&module).module;
    let core = lower_syntax_module_output_to_core(&module, &resolved);
    let function = core
        .functions
        .iter()
        .find(|function| function.name == "resolve")
        .expect("resolve function");
    let Some(CoreExpr::Case { scrutinee, clauses }) = &function.clauses[0].body.core_expr else {
        panic!(
            "expected outer case: {:?}",
            function.clauses[0].body.core_expr
        );
    };

    assert_eq!(scrutinee.as_ref(), &CoreExpr::Var("first".to_string()));
    assert_eq!(clauses.len(), 2, "expected success + synthesized fallback");
    assert!(
        matches!(clauses[1].body, CoreExpr::Var(_)),
        "expected the synthesized fallback to echo the unmatched value verbatim: {:?}",
        clauses[1].body
    );
}

#[test]
fn guarded_shape_grouped_let_keeps_fallback_outside_success_scope() {
    let source = "module guarded_shape_grouped_let_scope.\n\
                  shape Positive(value) = value where value > 0.\n\
                  pub read(input: Int): Int ->\n\
                      when {\n\
                          Positive(value) <- input\n\
                      } else {\n\
                          _ -> value\n\
                      };\n\
                      value.\n";
    let diagnostics = check_syntax_output(source);
    assert!(
        diagnostics.iter().any(|diagnostic| {
            matches!(diagnostic.severity, DiagSeverity::Error)
                && diagnostic
                    .message
                    .contains("refutable fallback cannot reference success binding `value`")
        }),
        "diagnostics: {diagnostics:?}"
    );
}
