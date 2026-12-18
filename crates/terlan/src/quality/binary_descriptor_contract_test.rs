use super::*;
use std::time::UNIX_EPOCH;

#[test]
fn repository_binary_descriptor_contract_is_current() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    run_binary_descriptor_contract(&root).expect("repository binary descriptor contract must pass");
}

#[test]
fn binary_descriptor_matrix_accepts_complete_fixture() {
    let root = make_quality_temp_dir("binary_descriptor_complete");
    write_complete_fixture(&root, complete_matrix());

    let summary = run_binary_descriptor_contract(&root).expect("complete fixture should pass");

    assert_eq!(REQUIRED_DESCRIPTOR_TYPES.len(), summary.descriptor_count);
    assert_eq!(REQUIRED_RUNTIME_TESTS.len(), summary.runtime_test_count);
    assert_eq!(3, summary.coverage_inventory_count);
    fs::remove_dir_all(root).expect("remove temp dir");
}

#[test]
fn binary_descriptor_matrix_rejects_missing_required_descriptor() {
    let root = make_quality_temp_dir("binary_descriptor_missing_required");
    write_complete_fixture(
        &root,
        r#"{
  "schema": "terlan.binary-descriptor.v2",
  "module": "std.binary.Binary",
  "stage": "typed-codecs",
  "descriptors": [],
  "runtime_tests": [],
  "coverage_inventories": [
    "std/RELEASE_MANIFEST.tsv",
    "tests/std/RELEASE_API_TESTS.tsv"
  ],
  "gate": "binary-descriptor-check"
}"#,
    );

    let error = run_binary_descriptor_contract(&root).expect_err("missing descriptors should fail");

    assert!(
        error.contains("missing descriptor type `UInt`"),
        "expected UInt diagnostic, got {error}"
    );
    fs::remove_dir_all(root).expect("remove temp dir");
}

#[test]
fn binary_descriptor_matrix_rejects_missing_test_anchor() {
    let root = make_quality_temp_dir("binary_descriptor_missing_test");
    write_complete_fixture(&root, complete_matrix());
    fs::write(
        root.join(STD_TEST_PATH),
        "module std.binary.BinaryTest.\n\
        // @test\n\
        // pub uint_descriptor_records_width(): Bool -> true.\n\
        pub uint_descriptor_records_width(): Bool -> true.\n",
    )
    .expect("overwrite test fixture");

    let error =
        run_binary_descriptor_contract(&root).expect_err("missing test anchors should fail");

    assert!(
        error.contains("references missing test `uint_descriptor_records_width`"),
        "expected missing test diagnostic, got {error}"
    );
    fs::remove_dir_all(root).expect("remove temp dir");
}

#[test]
fn binary_descriptor_contract_requires_protocol_encoding_docs() {
    let root = make_quality_temp_dir("binary_descriptor_docs");
    write_complete_fixture(&root, complete_matrix());
    fs::write(root.join(STD_README_PATH), "# std.binary\n").expect("overwrite README");

    let error = run_binary_descriptor_contract(&root).expect_err("missing docs terms should fail");

    assert!(
        error.contains("descriptor-directed protocol encoding"),
        "expected doc term diagnostic, got {error}"
    );
    fs::remove_dir_all(root).expect("remove temp dir");
}

fn complete_matrix() -> &'static str {
    include_str!("../../../../docs/compiler/type_spec/binary_descriptor_matrix.json")
}

#[test]
fn descriptor_methods_require_the_public_receiver_and_result_type() {
    let missing = |signature: &str| {
        let source = format!(
            "module std.binary.Binary.\n\
             // pub (length: CountedLength) make_counted_bytes(): BinaryDescriptor\n\
             {signature} -> make_rest()."
        );
        let module = crate::terlan_syntax::parse_module_as_syntax_output(&source).unwrap();
        validate_methods(&module.declarations)
            .iter()
            .any(|message| message.contains("CountedLength.make_counted_bytes()"))
    };
    assert!(!missing(
        "pub (size: CountedLength)\n    make_counted_bytes(): BinaryDescriptor"
    ));
    for signature in [
        "pub make_counted_bytes(length: CountedLength): BinaryDescriptor",
        "pub (length: ProtocolShape) make_counted_bytes(): BinaryDescriptor",
        "pub (length: CountedLength) make_counted_bytes(): Bool",
        "(length: CountedLength) make_counted_bytes(): BinaryDescriptor",
    ] {
        assert!(missing(signature), "{signature}");
    }
}

fn write_complete_fixture(root: &Path, matrix: &str) {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path = root.join(MATRIX_PATH);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, matrix).unwrap();
    for relative in [
        STD_SOURCE_PATH,
        STD_TEST_PATH,
        STD_README_PATH,
        RELEASE_MANIFEST_PATH,
        RELEASE_API_TESTS_PATH,
    ] {
        let dest = root.join(relative);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(repository.join(relative), dest).unwrap();
    }
}

fn make_quality_temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("terlan_quality_{label}_{nanos}"))
}
