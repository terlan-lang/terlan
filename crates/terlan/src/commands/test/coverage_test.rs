use super::{is_compiler_generated_callable, DeclarationCoverage};

#[test]
fn declaration_coverage_excludes_generated_aot_callables() {
    assert!(is_compiler_generated_callable(
        "$aot_closure_factory_without_cache_default_0"
    ));
    assert!(is_compiler_generated_callable(
        "$aot_hof_context__aot_comprehension_without_cache_default_1_0_0_3_0"
    ));
    assert!(!is_compiler_generated_callable(
        "$aot_generic_std.sync.Resource.inserted_0"
    ));
    assert!(is_compiler_generated_callable(
        "$aot_generic_std.binary.Binary.$constructor_call_BinaryCodec_2_35"
    ));
    assert!(!is_compiler_generated_callable("without_cache_default"));
    assert!(!is_compiler_generated_callable("$closure_user_named"));
}

#[test]
fn explicit_intrinsic_only_coverage_is_complete() {
    assert_eq!(
        DeclarationCoverage::default().finish(Some(100), true),
        Ok(true)
    );
}

#[test]
fn explicit_coverage_separates_registered_primitives_from_source_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Float.terl");
    std::fs::write(
        &file,
        r#"module std.core.Float.
@compiler.intrinsic
pub (value: Float) floor(): Float -> 0.0.
@compiler.intrinsic
pub from_string(value: String): Float -> 0.0.
@compiler.intrinsic
pub (value: Float) custom(): Float -> value.
pub (value: Float) source(): Float -> value.
"#,
    )
    .unwrap();
    let mut coverage = DeclarationCoverage::default();
    coverage.include_explicit_sources(&[file]).unwrap();
    let names = coverage
        .declarations
        .values()
        .map(|d| d.function.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["custom", "source"]);
    assert_eq!(coverage.finish(Some(100), true), Ok(false));
}

#[test]
fn inferred_empty_coverage_remains_an_error() {
    let error = DeclarationCoverage::default()
        .finish(Some(100), false)
        .expect_err("inferred coverage must include source declarations");
    assert!(error.contains("error[test.coverage.empty]"));
}
