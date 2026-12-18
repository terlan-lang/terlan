use super::*;
use crate::terlan_hir::{
    resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
};
use crate::terlan_syntax::parse_module_as_syntax_output;

fn lower(source: &str) -> CoreModule {
    lower_with_provider(source, "module provider.\npub type NotFound.\n")
}

fn lower_with_provider(source: &str, provider: &str) -> CoreModule {
    let provider = parse_module_as_syntax_output(provider).expect("provider source");
    let interfaces = HashMap::from([(
        "provider".to_string(),
        syntax_module_output_to_interface(&provider),
    )]);
    let syntax = parse_module_as_syntax_output(source).expect("consumer source");
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    lower_syntax_module_output_to_core(&syntax, &resolved)
}

/// Renaming a singleton type must preserve its canonical value and pattern.
#[test]
fn imported_singleton_alias_retains_atom_value_and_case_pattern() {
    let core = lower("module consumer.\nimport provider.{NotFound as Missing}.\npub value(): Atom -> Missing.\npub matches(value: Atom): Bool -> case value { Missing -> true; _ -> false }.\n");
    let value = core
        .functions
        .iter()
        .find(|function| function.name == "value")
        .unwrap();
    assert_eq!(
        value.clauses[0].body.core_expr,
        Some(CoreExpr::Atom("not_found".to_string()))
    );
    let matches = core
        .functions
        .iter()
        .find(|function| function.name == "matches")
        .unwrap();
    let Some(CoreExpr::Case { clauses, .. }) = &matches.clauses[0].body.core_expr else {
        panic!("case expression");
    };
    assert_eq!(
        clauses[0].pattern,
        CorePattern::Atom("not_found".to_string())
    );
}

/// An imported type name does not replace a same-spelled lexical parameter.
#[test]
fn imported_singleton_alias_does_not_capture_local_parameter() {
    let core = lower("module consumer.\nimport provider.{NotFound as Missing}.\npub shadow(Missing: Int): Int -> Missing.\n");
    assert_eq!(
        core.functions[0].clauses[0].body.core_expr,
        Some(CoreExpr::Var("Missing".to_string()))
    );
    core.binding_identities
        .validate()
        .expect("preserved binding evidence");
}

/// The aliased value must also survive expression lowering inside a case arm.
#[test]
fn imported_singleton_alias_retains_identity_in_comparison() {
    let core = lower("module consumer.\nimport provider.{NotFound as Missing}.\npub matches(value: Atom): Bool -> case value { _ -> value == Missing }.\n");
    let Some(CoreExpr::Case { clauses, .. }) = &core.functions[0].clauses[0].body.core_expr else {
        panic!("case expression");
    };
    assert_eq!(
        clauses[0].body,
        CoreExpr::BinaryOp {
            operator: "==".into(),
            left: Box::new(CoreExpr::Var("value".into())),
            right: Box::new(CoreExpr::Atom("not_found".into())),
        }
    );
}

#[test]
fn imported_singleton_alias_retains_identity_in_lambda_pattern() {
    let core = lower("module consumer.\nimport provider.{NotFound as Missing}.\npub value(): Atom -> let _identity = ((Missing) -> Missing); Missing.\n");
    let Some(CoreExpr::Let { bindings, body }) = &core.functions[0].clauses[0].body.core_expr
    else {
        panic!("let expression");
    };
    let CoreExpr::Lam {
        params,
        body: lambda_body,
        ..
    } = &bindings[0].value
    else {
        panic!("lambda")
    };
    assert_eq!(params, &[CorePattern::Atom("not_found".into())]);
    assert_eq!(**lambda_body, CoreExpr::Atom("not_found".into()));
    assert_eq!(**body, CoreExpr::Atom("not_found".into()));
}

#[test]
fn canonical_singleton_imports_preserve_atom_values_without_capturing_parameters() {
    let core = lower("module consumer.\nimport provider.{NotFound}.\npub value(): Atom -> NotFound.\npub shadow(NotFound: Int): Int -> NotFound.\n");
    let value = core
        .functions
        .iter()
        .find(|function| function.name == "value")
        .unwrap();
    assert_eq!(
        value.clauses[0].body.core_expr,
        Some(CoreExpr::Atom("not_found".into()))
    );
    let shadow = core
        .functions
        .iter()
        .find(|function| function.name == "shadow")
        .unwrap();
    assert_eq!(
        shadow.clauses[0].body.core_expr,
        Some(CoreExpr::Var("NotFound".into()))
    );
}

/// Public re-exports retain their singleton value rather than a runtime variable.
#[test]
fn local_singleton_reexport_retains_atom_value() {
    let core = lower(
        "module consumer. pub type Missing = provider.NotFound. pub value(): Atom -> Missing.",
    );
    assert_eq!(
        core.functions[0].clauses[0].body.core_expr,
        Some(CoreExpr::Atom("not_found".into()))
    );
}

#[test]
fn unrenamed_singleton_import_retains_atom_value() {
    let core = lower("module consumer. import provider.{NotFound}. pub value(): Atom -> NotFound.");
    assert_eq!(
        core.functions[0].clauses[0].body.core_expr,
        Some(CoreExpr::Atom("not_found".into()))
    );
}

#[test]
fn imported_singleton_default_is_materialized_as_its_canonical_atom() {
    let core = lower("module consumer.\nimport provider.{NotFound as Missing}.\npub value(input: Atom = Missing): Atom -> input.\npub run(): Atom -> value().\n");
    let run = core.functions.iter().find(|f| f.name == "run").unwrap();
    let Some(CoreExpr::Call { args, .. }) = &run.clauses[0].body.core_expr else {
        panic!("expected a local call: {:?}", run.clauses[0].body.core_expr);
    };
    assert_eq!(args, &[CoreExpr::Atom("not_found".into())]);
}

/// Reusing a local import name must respect the provider selected in this resolution.
#[test]
fn singleton_aliases_follow_each_resolved_selection() {
    let provider = "module provider.\npub type NotFound.\npub type TimedOut.\n";
    for (selected, expected) in [
        ("NotFound", "not_found"),
        ("TimedOut", "timed_out"),
        ("NotFound", "not_found"),
    ] {
        let source = format!(
            "module consumer.\nimport provider.{{{selected} as Failure}}.\npub value(): Atom -> Failure.\n"
        );
        let core = lower_with_provider(&source, provider);
        assert_eq!(
            core.functions[0].clauses[0].body.core_expr,
            Some(CoreExpr::Atom(expected.into()))
        );
    }
}

#[test]
fn selected_singleton_method_keeps_its_receiver_even_when_renamed() {
    let provider = r#"module provider.
pub type On.
pub type Off.
pub type Mode = On | Off.
pub (mode: Mode) accepts(n: Int): Bool -> mode == On and n > 0.
pub (mode: Mode) enabled(): Bool -> mode == On.
"#;
    for (import, value) in [("On", "On"), ("On as Active", "Active")] {
        let core = lower_with_provider(
            &format!("module consumer.\nimport provider.{{{import}}}.\npub test(): Bool -> {value}.accepts(3).\npub active(): Bool -> {value}.enabled().\n"),
            provider,
        );
        for (name, method, args) in [
            (
                "test",
                "accepts",
                vec![CoreExpr::Atom("on".into()), CoreExpr::Int(3)],
            ),
            ("active", "enabled", vec![CoreExpr::Atom("on".into())]),
        ] {
            let function = core.functions.iter().find(|f| f.name == name).unwrap();
            let body = &function.clauses[0].body.core_expr;
            let Some(CoreExpr::RemoteCall {
                function,
                args: actual,
                ..
            }) = body
            else {
                panic!("expected {method} receiver call, got {body:?}");
            };
            assert_eq!(function, method);
            assert_eq!(actual, &args);
        }
    }
}
