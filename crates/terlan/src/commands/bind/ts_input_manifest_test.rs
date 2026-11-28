use super::ts_input_manifest::{
    load_ts_input_manifest, validate_generator_metadata, TsInputGenerator,
};
use crate::support::test_fs;

/// Current committed TypeScript DOM input manifest path used by tests.
const STD_JS_DOM_INPUT_MANIFEST: &str = "std/js/manifests/std_js_dom_inputs.json";

/// Returns the repository root for bind-command tests.
///
/// Inputs:
/// - None.
///
/// Output:
/// - Absolute repository root path.
///
/// Transformation:
/// - Starts from `crates/terlan` and walks two parents to the repository
///   root used by committed std fixtures.
fn repo_root() -> std::path::PathBuf {
    test_fs::repo_root()
}

/// Verifies the committed `std.js` DOM TypeScript input manifest is valid.
///
/// Inputs:
/// - The committed manifest at `STD_JS_DOM_INPUT_MANIFEST`.
/// - The committed tiny TypeScript DOM fixture referenced by that manifest.
///
/// Output:
/// - Test passes when required T0.1 metadata and the pinned SHA-256 match,
///   including when the recorded generator predates the consuming compiler.
///
/// Transformation:
/// - Runs the same manifest validator intended for release preflight so input
///   pinning is checked before TypeScript parser ingestion exists.
#[test]
fn committed_std_js_dom_input_manifest_is_valid() {
    load_ts_input_manifest(
        &repo_root(),
        std::path::Path::new(STD_JS_DOM_INPUT_MANIFEST),
    )
    .unwrap_or_else(|err| {
        panic!(
            "expected committed TypeScript input manifest `{}` to validate: {err}",
            STD_JS_DOM_INPUT_MANIFEST
        )
    });
}

/// Keeps generator provenance independent of the consuming compiler release.
#[test]
fn older_generator_provenance_remains_valid() {
    let generator = TsInputGenerator {
        name: "terlc".to_string(),
        version: "0.0.1".to_string(),
        profile: "typescript-standard-js-dom".to_string(),
        oxc_parser: true,
    };
    assert_eq!(validate_generator_metadata(&generator), Ok(()));
}

/// Rejects missing provenance while permitting an older concrete version.
#[test]
fn empty_generator_provenance_is_rejected() {
    let generator = TsInputGenerator {
        name: "terlc".to_string(),
        version: "".to_string(),
        profile: "typescript-standard-js-dom".to_string(),
        oxc_parser: true,
    };
    assert_eq!(
        validate_generator_metadata(&generator),
        Err("ts_bindgen.input_manifest_generator_version_empty".to_string())
    );
}
