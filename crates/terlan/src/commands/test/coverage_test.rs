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
fn inferred_empty_coverage_remains_an_error() {
    let error = DeclarationCoverage::default()
        .finish(Some(100), false)
        .expect_err("inferred coverage must include source declarations");
    assert!(error.contains("error[test.coverage.empty]"));
}
