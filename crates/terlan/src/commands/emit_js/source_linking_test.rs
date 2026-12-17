//! Library linking must preserve provider behavior and lexical module identity.

use super::*;

#[test]
fn shared_binding_cores_are_isolated_and_rechecked_after_edits() {
    use crate::validation::target_profile::TargetProfile;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("Document.terl");
    let module = "std.js.Dom.Document";
    let mut linker = JsLinker::new(TargetProfile::JsBrowser, None);
    let source = "module std.js.Dom.Document. pub opaque type Document.";
    std::fs::write(&path, source).unwrap();
    let mut first = linker.provider(module, &path).unwrap();
    assert_eq!(linker.source_bytes, source.len());
    first.types.clear();
    let second = linker.provider(module, &path).unwrap();
    assert_eq!(second.types.len(), 1);
    assert_eq!(linker.source_bytes, source.len());
    assert!(matches!(
        linker.provider("other.Document", &path),
        Err(SourceLinkError::ModuleMismatch { .. })
    ));
    linker.provider(module, &path).unwrap();
    std::fs::write(&path, "invalid source").unwrap();
    assert!(matches!(
        linker.provider(module, &path),
        Err(SourceLinkError::Compile { .. })
    ));
    assert_eq!(linker.source_bytes, 0);
    std::fs::write(&path, "module project.Local. pub read(): Int -> 2.").unwrap();
    linker.provider("project.Local", &path).unwrap();
    assert!(linker.bindings.is_empty());
}

#[test]
fn source_library_failures_preserve_phase_and_io_cause() {
    use std::error::Error;
    let root = tempfile::tempdir().unwrap();
    let provider = root.path().join("std/source/Fixture.terl");
    std::fs::create_dir_all(provider.parent().unwrap()).unwrap();
    let cores = checked_cores(&[
        "module source_failures. import std.source.Fixture. pub check(): Bool -> true.",
        "module std.source.Fixture. pub value(): Int -> 1.",
    ]);
    let path = root.path().join("std/consumer.terl");
    std::fs::write(&provider, [0xff]).unwrap();
    let error = link_libraries(&cores[0], &path).unwrap_err();
    assert!(
        matches!(&error, SourceLinkError::Read { source, .. } if source.kind() == std::io::ErrorKind::InvalidData)
    );
    assert!(error.source().unwrap().is::<std::io::Error>());
    assert!(error.to_string().contains("Fixture.terl"));

    std::fs::write(&provider, "not a Terlan module").unwrap();
    let error = link_libraries(&cores[0], &path).unwrap_err();
    assert!(
        matches!(&error, SourceLinkError::Compile { module } if module == "std.source.Fixture")
    );
    assert!(error.to_string().contains("cannot compile source library"));
    assert!(error.source().is_none());

    std::fs::write(&provider, "module wrong.Owner. pub value(): Int -> 1.").unwrap();
    let error = link_libraries(&cores[0], &path).unwrap_err();
    assert!(
        matches!(&error, SourceLinkError::ModuleMismatch { expected, actual } if expected == "std.source.Fixture" && actual == "wrong.Owner")
    );
    assert!(error.to_string().contains("declares `wrong.Owner`"));
    let error = SourceLinkError::Analysis("error[native_ir.test]: evidence".into());
    assert!(error
        .source()
        .unwrap()
        .is::<crate::compiler::native_ir::NativeIrError>());
    assert!(error.to_string().contains("evidence"));
}

#[test]
fn links_implicit_core_receivers_through_the_formal_pipeline() {
    let source = r#"
module source_library_smoke.
pub check(): Bool -> "".is_empty() and not "text".is_empty()
    and "a".append("b") == "ab" and "hello".to_string() == "hello".
"#;
    let compiled = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "source_library_smoke.terl",
        source,
        crate::DiagnosticFormat::default(),
        None,
        crate::validation::native_policy::NativePolicy::default(),
        crate::validation::target_profile::TargetProfile::JsShared,
    )
    .expect("compile source module");
    let linked = link_libraries(&compiled.core, Path::new("source_library_smoke.terl"))
        .expect("link real library");
    assert_js_check(&linked);
}

#[test]
fn maps_present_and_absent_options_with_an_imported_function() {
    let source = r#"
module option_map_smoke.
import std.core.Option.{None, Some, map, with_default}.
import std.core.String.
import std.core.Option.{Option}.

is_present_empty(value: Option[String]): Bool ->
    value.map(String.is_empty).with_default(false).

pub check(): Bool ->
    is_present_empty(Some("")) and not is_present_empty(None).
"#;
    let compiled = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "option_map_smoke.terl",
        source,
        crate::DiagnosticFormat::default(),
        None,
        crate::validation::native_policy::NativePolicy::default(),
        crate::validation::target_profile::TargetProfile::JsShared,
    )
    .expect("compile source module");
    let linked = link_libraries(&compiled.core, Path::new("option_map_smoke.terl"))
        .expect("link Option and String");
    assert_js_check(&linked);
}

#[test]
fn defaults_union_valued_options_with_one_arm() {
    let source = r#"
module option_union_default.
import std.core.Option.{None, Some, with_default}.
import std.core.Option.{Option}.

default_first[A](fallback: A, value: Option[A]): A ->
    value.with_default(fallback).

default_on_left(value: Option[String | Int]): String | Int ->
    default_first[String | Int]("fallback", value).

default_on_right(value: Option[String | Int]): String | Int ->
    value.with_default("fallback").

pub check(): Bool ->
    case {default_on_right(None), default_on_left(Some(42))} {
        {"fallback", 42} -> true;
        _ -> false
    }.
"#;
    let compiled = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "option_union_default.terl",
        source,
        crate::DiagnosticFormat::default(),
        None,
        crate::validation::native_policy::NativePolicy::default(),
        crate::validation::target_profile::TargetProfile::JsShared,
    )
    .expect("compile source module");
    let linked = link_libraries(&compiled.core, Path::new("option_union_default.terl"))
        .expect("link Option");
    assert_js_check(&linked);
}

fn assert_js_check(linked: &CoreModule) -> String {
    let js = crate::commands::emit_js::direct_ast::emit_core_module_with_direct_oxc_ast(linked)
        .unwrap_or_else(|| panic!("unsupported linked source: {}", linked.contract_text()));
    let output = std::process::Command::new("node")
        .args([
            "--input-type=module",
            "--eval",
            &format!("{js}\nif (!check()) process.exit(1);"),
        ])
        .output()
        .expect("execute linked module");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    js
}

#[test]
fn links_changed_library_bodies_without_name_substitution() {
    let sources = [
        r#"
module consumer.
import std.core.String.
import std.core.String.{append as join, is_empty as empty}.
pub check(): Bool -> "a".append("b") == "ba" and "text".is_empty()
    and join("a", "b") == "ba" and empty("text").
"#,
        r#"
module std.core.String.
pub (left: String) append(right: String): String -> combine(right, left).
pub (value: String) is_empty(): Bool -> value != "".
combine(left: String, right: String): String -> left + right.
pub unused(): Int -> 123.
"#,
    ];
    let linked = link_cores(checked_cores(&sources)).expect("link source bodies");
    assert_eq!(linked.functions.len(), 4);
    let js = assert_js_check(&linked);
    assert!(js.contains("combine$2(right, left)"), "{js}");
    assert!(js.contains("return !$terlan$equal(value,"), "{js}");
    assert!(!js.contains("unused"), "{js}");
}

#[test]
fn source_linker_preserves_explicit_long_named_generic_exports() {
    let mut cores = checked_cores(&[r#"
module generic_export.
pub opaque type View[TArrayBuffer].
pub buffer_typechecks[TArrayBuffer](_receiver: View[TArrayBuffer], value: TArrayBuffer): TArrayBuffer ->
    value.
"#]);
    crate::commands::emit_js::js_bindings::materialize(&mut cores[0]);

    let linked = link_cores(cores).expect("link explicit generic export");

    assert!(linked
        .functions
        .iter()
        .any(|function| function.name == "buffer_typechecks"));
}

#[test]
fn rejects_colliding_javascript_exports_instead_of_overwriting_a_body() {
    let cores = checked_cores(&[
        "module overloaded. pub value(): Int -> 1. pub value(input: Int): Int -> input.",
    ]);
    let error = link_cores(cores).expect_err("JavaScript cannot export two values under one name");
    assert!(
        matches!(&error, SourceLinkError::DuplicateSymbol { function, .. } if function == "overloaded.value")
    );
    assert!(
        error.to_string().contains("unique function identity"),
        "{error}"
    );
}

fn checked_cores(sources: &[&str]) -> Vec<CoreModule> {
    let syntaxes = sources
        .iter()
        .map(|source| {
            crate::terlan_syntax::parse_module_as_syntax_output(source).expect("parse provider")
        })
        .collect::<Vec<_>>();
    let interfaces = syntaxes
        .iter()
        .map(|syntax| {
            let interface = crate::terlan_hir::syntax_module_output_to_interface(syntax);
            (interface.module.clone(), interface)
        })
        .collect();
    syntaxes
        .iter()
        .map(|syntax| {
            let resolved = crate::terlan_hir::resolve_syntax_module_output_with_interfaces(
                syntax,
                &interfaces,
            )
            .module;
            let diagnostics =
                crate::terlan_typeck::type_check_syntax_module_output(syntax, &resolved);
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            crate::terlan_typeck::lower_syntax_module_output_to_core(syntax, &resolved)
        })
        .collect()
}

#[test]
fn source_linker_retains_cached_interfaces_for_transitive_project_imports() {
    let root = tempfile::tempdir().unwrap();
    let source_dir = root.path().join("src/app");
    let cache = root.path().join("cache");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(
        source_dir.join("Leaf.terl"),
        "module app.Leaf. pub value(): Int -> 41.",
    )
    .unwrap();
    std::fs::write(
        source_dir.join("Middle.terl"),
        "module app.Middle. import app.Leaf. pub value(): Int -> Leaf.value() + 1.",
    )
    .unwrap();
    std::fs::write(
        cache.join("app.Leaf.typi"),
        "module app.Leaf. pub value(): Int.",
    )
    .unwrap();
    std::fs::write(
        cache.join("app.Middle.typi"),
        "module app.Middle. pub value(): Int.",
    )
    .unwrap();
    let path = source_dir.join("Root.terl");
    let compiled = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        &path.to_string_lossy(),
        "module app.Root. import app.Middle. pub check(): Bool -> Middle.value() == 42.",
        crate::DiagnosticFormat::default(),
        Some(&cache),
        crate::validation::native_policy::NativePolicy::default(),
        crate::validation::target_profile::TargetProfile::JsShared,
    )
    .expect("compile project consumer");
    let linked = JsLinker::new(
        crate::validation::target_profile::TargetProfile::JsShared,
        Some(&cache),
    )
    .link(&compiled.core, &path)
    .expect("link transitive project sources using the same interfaces");
    assert_js_check(&linked);
}

#[test]
fn interpolation_uses_show_implementations_in_javascript() {
    let source = r#"
module interpolation_js.
import std.core.String.{Show}.
pub struct Label { value: Int }.
pub impl Show for Label {
    (value: Label) to_string(): String -> "label:${value.value}".
}.
render[T: Show](value: T): String -> "<${value}>".
pub check(): Bool ->
    "${42} ${-7} ${true} ${1.5} ${"text"} ${Unit}" == "42 -7 true 1.5 text unit"
    and render(Label { value: 7 }) == "<label:7>"
    and render(42) == "<42>"
    and "é \${value} {text} ${1 + 2} ${"inner ${4}"}" == "é \${value} {text} 3 inner 4".
"#;
    let compiled = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "interpolation_js.terl",
        source,
        crate::DiagnosticFormat::default(),
        None,
        crate::validation::native_policy::NativePolicy::default(),
        crate::validation::target_profile::TargetProfile::JsShared,
    )
    .expect("compile interpolation");
    let linked = link_libraries(&compiled.core, Path::new("interpolation_js.terl"))
        .expect("resolve Show implementations");
    assert_js_check(&linked);
}

#[test]
fn private_functions_passed_as_values_remain_in_javascript_output() {
    let cores = checked_cores(&[r#"
module callback_value.
pub check(): Bool -> apply(callback) == 7.
apply(run: () -> Int): Int -> run().
callback(): Int -> 7.
"#]);
    let linked = link_cores(cores).expect("link named callback");
    assert_js_check(&linked);
}

#[test]
fn generic_exports_retain_private_helpers_for_erased_javascript_calls() {
    let cores = checked_cores(&[r#"
module generic_helpers.
pub struct Box[T] { run: (T) -> T, }.
pub create[T](): Box[T] -> Box {run: ((value) -> forward(value))}.
forward[T](value: T): T -> identity(value).
identity[T](value: T): T -> value.
"#]);
    let linked = link_cores(cores).expect("link private generic helpers");
    let js = crate::commands::emit_js::direct_ast::emit_core_module_with_direct_oxc_ast(&linked)
        .expect("emit generic factory");
    let output = std::process::Command::new("node")
        .args([
            "--input-type=module",
            "--eval",
            &format!("{js}\nif (create().run(17) !== 17 || create().run('text') !== 'text') process.exit(1);"),
        ])
        .output()
        .expect("execute exported factory with two runtime types");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
