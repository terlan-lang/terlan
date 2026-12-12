use super::*;

/// Verifies `.terls` syntax reaches the maintained checked VM pipeline.
#[test]
fn script_source_synthesizes_a_typed_core_entrypoint() {
    let source = "answer = 40 + 2;\nassert_equal(answer, 42);\nanswer.\n";
    let artifacts = compile_syntax_module_through_phases_with_profile(
        "/tmp/scripts/Answer.terls",
        source,
        DiagnosticFormat::Text {
            color: crate::ColorChoice::Never,
        },
        None,
        NativePolicy::NativeBoundaryOptional,
        TargetProfile::Vm,
    )
    .expect("compile script through checked VM phases");

    assert_eq!(artifacts.syntax_output.module_name, "scripts.Answer");
    assert_eq!(artifacts.core.module, "scripts.Answer");
    let main = artifacts
        .core
        .functions
        .iter()
        .find(|function| function.name == "main" && function.arity == 0)
        .expect("synthetic main/0");
    assert_eq!(main.return_type, "Dynamic");
    assert_eq!(
        main.core_return_type,
        Some(crate::terlan_typeck::CoreType::Dynamic)
    );
}

/// Reuse must retain source edits, parse mode, script identity and caller isolation.
#[test]
fn source_reuse_preserves_script_context_and_changed_bytes() {
    let source = "1.\n";
    let mut first = parse_source_as_syntax_output("scripts/First.terls", source).unwrap();
    let second = parse_source_as_syntax_output("scripts/Second.terls", source).unwrap();
    assert_eq!(first.module_name, "scripts.First");
    assert_eq!(second.module_name, "scripts.Second");
    assert!(parse_source_as_syntax_output("scripts/First.terl", source).is_err());
    let original = first.clone();
    first.module_name = "caller.changed".into();
    assert_eq!(
        parse_source_as_syntax_output("scripts/First.terls", source).unwrap(),
        original
    );
    assert_ne!(
        parse_source_as_syntax_output("scripts/First.terls", "2.\n").unwrap(),
        original
    );
    assert!(parse_source_as_syntax_output("scripts/First.terls", "(").is_err());
}
