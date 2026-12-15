/// Verifies checked external templates become CoreIR-owned render plans.
///
/// Inputs:
/// - One source module, template declaration, and external HTML template.
///
/// Output:
/// - The Core module retains the parsed tree, checked prop type, and lowered
///   default expression.
///
/// Transformation:
/// - Runs the complete formal pipeline and inspects only its CoreIR handoff.
#[test]
fn formal_pipeline_carries_validated_template_render_plans_into_core_ir() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "terlan-core-template-plan-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(root.join("templates")).expect("create template fixture");
    let source_path = root.join("View.terl");
    std::fs::write(
        root.join("templates/page.terl.html"),
        "<main data-title=\"${title}\">${title}:${count * 2}</main>",
    )
    .expect("write template");
    let source = "module app.View.\n\nimport std.template.Template.\n\ntemplate Page from \"./templates/page.terl.html\" {\n    title: String = \"Default\",\n    count: Int = 7\n}.\n\npub page(): Template.Html ->\n    Page().\n";
    std::fs::write(&source_path, source).expect("write source");

    let artifacts = compile_syntax_module_through_phases_with_profile(
        &source_path.to_string_lossy(),
        source,
        DiagnosticFormat::Text {
            color: crate::ColorChoice::Never,
        },
        None,
        NativePolicy::NativeBoundaryOptional,
        TargetProfile::Vm,
    )
    .expect("compile template fixture");

    std::fs::remove_file(root.join("templates/page.terl.html"))
        .expect("remove checked template source");

    let [plan] = artifacts.core.templates.as_slice() else {
        panic!("expected one CoreIR template plan");
    };
    assert_eq!(plan.name, "Page");
    assert_eq!(plan.source_path, "./templates/page.terl.html");
    assert_eq!(plan.template.nodes.len(), 1);
    assert_eq!(plan.props.len(), 2);
    assert_eq!(plan.props[0].name, "title");
    assert_eq!(plan.props[0].ty, crate::terlan_typeck::CoreType::String);
    assert_eq!(
        plan.props[0].default,
        Some(crate::terlan_typeck::CoreExpr::Binary(
            "\"Default\"".to_string()
        ))
    );
    assert_eq!(plan.expressions.len(), 1);
    assert_eq!(plan.expressions[0].source, "count * 2");
    assert_eq!(plan.expressions[0].ty, crate::terlan_typeck::CoreType::Int);
    assert_eq!(
        plan.expressions[0].expr.contract_text(),
        "BinaryOp(*;Var(count), Int(2))"
    );

    std::fs::remove_dir_all(root).expect("cleanup");
}

/// Verifies termination obligations survive the complete checked pipeline.
#[test]
fn formal_pipeline_exposes_validated_termination_evidence() {
    let source = "module app.TerminationEvidence.\n\n\
        pub countdown(n: Int): Int ->\n\
            if { n > 0 -> countdown(n - 1); true -> 0 }.\n";
    let artifacts = compile_syntax_module_through_phases_with_profile(
        "/tmp/app/TerminationEvidence.terl",
        source,
        DiagnosticFormat::Text {
            color: crate::ColorChoice::Never,
        },
        None,
        NativePolicy::NativeBoundaryOptional,
        TargetProfile::Vm,
    )
    .expect("compile termination evidence fixture");
    crate::terlan_typeck::validate_core_termination_evidence(&artifacts.core)
        .expect("formal pipeline certificate");
    let proof = artifacts
        .core
        .termination
        .function("countdown", 1)
        .expect("countdown evidence");

    assert_eq!(
        proof.state,
        crate::terlan_typeck::CoreTerminationState::Proven
    );
    assert_eq!(
        proof.reason,
        crate::terlan_typeck::CoreTerminationReason::GuardedIntegerDescent
    );
    assert!(artifacts
        .core
        .contract_text()
        .contains("termination=countdown/1 state=Proven"));
}

/// Verifies lexical declarations and references survive the checked pipeline.
#[test]
fn formal_pipeline_exposes_validated_binding_identity_evidence() {
    let source = r#"
module app.BindingEvidence.

pub choose(value: Int, pair: {Int, Int}): Int ->
    case pair {
        {value, _} -> value;
        _ -> value
    }.
"#;
    let artifacts = compile_syntax_module_through_phases_with_profile(
        "/tmp/app/BindingEvidence.terl",
        source,
        DiagnosticFormat::Text {
            color: crate::ColorChoice::Never,
        },
        None,
        NativePolicy::NativeBoundaryOptional,
        TargetProfile::Vm,
    )
    .expect("compile binding identity fixture");
    artifacts
        .core
        .binding_identities
        .validate()
        .expect("formal pipeline binding evidence");

    let values = artifacts
        .core
        .binding_identities
        .bindings
        .iter()
        .filter(|binding| binding.name == "value")
        .collect::<Vec<_>>();
    assert_eq!(values.len(), 2, "{values:#?}");
    assert_ne!(values[0].id, values[1].id);
    assert_ne!(values[0].region, values[1].region);
    assert!(artifacts
        .core
        .binding_identities
        .references_for(values[0].id)
        .1
        .iter()
        .any(|reference| reference.name == "value"));
    assert!(artifacts
        .core
        .binding_identities
        .references_for(values[1].id)
        .1
        .iter()
        .any(|reference| reference.name == "value"));
}
use super::*;

fn check_prepared(source: &str, policy: NativePolicy) -> CompileSyntaxModuleThroughPhasesResult {
    let path = PathBuf::from("fixture/Selected.terl");
    let syntax = parse_source_as_syntax_output(&path.to_string_lossy(), source).unwrap();
    let input = (path, source.to_owned(), syntax);
    compile_syntax_module_with_interfaces(
        ModuleSource::Prepared(&input),
        DiagnosticFormat::Text {
            color: crate::ColorChoice::Never,
        },
        InterfaceInputs::new(None, None),
        policy,
        TargetProfile::Vm,
        TargetProfileCheckOptions::default(),
    )
}

#[test]
fn prepared_syntax_preserves_native_policy_and_type_diagnostics() {
    let native = check_prepared(
        "module fixture.Selected.\n@compiler.native\npub value(): Int.\n",
        NativePolicy::Pure,
    );
    assert_eq!(native.exit_code, ExitCode::from(1));
    assert_eq!(native.parse_diagnostics[0].code, "NATIVE_POLICY");

    let invalid = check_prepared(
        "module fixture.Selected.\npub value(): Int -> true.\n",
        NativePolicy::NativeBoundaryOptional,
    );
    assert_eq!(invalid.exit_code, ExitCode::from(1));
    assert!(invalid.parse_diagnostics.is_empty());
    assert!(!invalid.typecheck_diagnostics.is_empty());
}

#[test]
fn resolver_owns_repeated_receiver_arguments_without_hiding_body_errors() {
    let result = check_prepared(
        r#"module fixture.Selected.
pub struct Interval { low: Int, high: Int }.
pub trait Validate[T] {
    (value: T) validate(): Bool.
}.
pub impl Validate[Interval] for Interval {
    (value: Interval) validate(): Bool -> value.low <= value.high.
}.
pub valid[T: Validate[T]](value: T): Bool -> value.validate().
pub invalid(): Int -> true.
"#,
        NativePolicy::NativeBoundaryOptional,
    );
    assert_eq!(result.exit_code, ExitCode::from(1));
    assert_eq!(result.resolve_diagnostics.len(), 2);
    let errors = &result.resolve_diagnostics;
    assert_ne!(errors[0].span_start, errors[1].span_start);
    assert!(errors
        .iter()
        .any(|d| d.message.contains("trait `Validate`")));
    assert!(errors
        .iter()
        .any(|d| d.message.contains("bound `Validate`")));
    assert_eq!(result.typecheck_diagnostics.len(), 1);
    let body_error = &result.typecheck_diagnostics[0];
    assert!(body_error.span_start > errors.iter().map(|d| d.span_end).max().unwrap());
}
