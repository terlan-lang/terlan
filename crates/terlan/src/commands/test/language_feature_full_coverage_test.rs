//! Runs the compiler's own source corpus through the normal VM test command.

use crate::support::test_fs::{repo_root, TestDirectory};
use crate::{CliCommand, CliState};
use std::process::ExitCode;

/// The coverage matrices check declared anchors. Require executable behavior
/// for every positive file, including new files added outside the corpus.
#[test]
fn source_programs_execute_on_the_vm() {
    let root = repo_root();
    let output = TestDirectory::new("language-features", "source-to-vm");
    let mut args = vec!["--target".to_owned(), "terlan-vm".to_owned()];
    for suite in [
        "tests/language",
        "tests/binary",
        "tests/operator",
        "tests/comparison",
        "tests/pattern",
        "tests/template",
        "tests/test_model/positive",
        "std/core",
        "std/collections",
        "std/vm/BytesTest.terl",
        "std/vm/BitStringTest.terl",
    ] {
        args.push(root.join(suite).display().to_string());
    }
    for matrix in [
        "language_feature_coverage_matrix.json",
        "operator_coverage_matrix.json",
        "pattern_matching_support_matrix.json",
    ] {
        let path = root.join("docs/compiler/type_spec").join(matrix);
        let contents =
            std::fs::read(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        let matrix: serde_json::Value = serde_json::from_slice(&contents).expect("coverage matrix");
        let files = matrix["positive_test_files"]
            .as_array()
            .expect("positive test files");
        assert!(
            !files.is_empty(),
            "{} has no positive test files",
            path.display()
        );
        for file in files {
            let file = root.join(file.as_str().expect("test file path"));
            assert!(
                file.is_file() && super::is_test_source_path(&file.to_string_lossy()),
                "invalid test file {}",
                file.display()
            );
            args.push(file.display().to_string());
        }
    }
    // The batch runner deduplicates files and shares compilation per suite.
    let status = super::run(
        CliCommand {
            verb: Some("test".into()),
            args,
        },
        CliState {
            out_dir: output.join("out"),
            cache_dir: Some(output.join("cache")),
            ..CliState::default()
        },
    );
    assert_eq!(status, ExitCode::SUCCESS);
}
