use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{doctor_project, parse_doctor_args};

/// Creates an isolated doctor test directory.
fn doctor_test_dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "terlan_doctor_{name}_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    fs::create_dir_all(&path).expect("create doctor test dir");
    path
}

/// A successful compiler check must not make the same project fail doctor.
#[test]
fn doctor_accepts_current_check_outputs() {
    let root = doctor_test_dir("current_check_outputs");
    fs::create_dir_all(root.join("app")).unwrap();
    let source = root.join("app/Main.terl");
    fs::write(&source, "module app.Main.\npub value(): Int -> 7.\n").unwrap();
    for relative in [".terlan", "_build/.terlan"] {
        let cache = root.join(relative);
        let state = crate::CliState {
            cache_dir: Some(cache.clone()),
            out_dir: root.join("_build"),
            incremental: true,
            ..Default::default()
        };
        let check =
            || crate::commands::check::run_check_dir(&root.to_string_lossy(), state.clone(), None);
        assert_eq!(check(), std::process::ExitCode::SUCCESS);
        assert!(cache
            .join(crate::commands::interface_cache::CACHE_FILE_NAME)
            .is_file());
        assert!(doctor_project(&root).unwrap().is_empty());
        assert_eq!(check(), std::process::ExitCode::SUCCESS);
        assert!(doctor_project(&root).unwrap().is_empty());
    }
    fs::create_dir_all(root.join("summaries")).unwrap();
    fs::write(
        root.join("summaries/api.typi"),
        "module api.\npub value(): Int.\n",
    )
    .unwrap();
    fs::write(
        root.join("summaries/std.core.typi"),
        "std.core\nmodule Int\n",
    )
    .unwrap();
    assert!(doctor_project(&root).unwrap().is_empty());
    fs::remove_dir_all(root).unwrap();
}

/// Verifies doctor argument parsing accepts the default project directory.
///
/// Inputs:
/// - Empty command-local argument vector.
///
/// Output:
/// - Parsed current-directory path.
///
/// Transformation:
/// - Locks the public command shape before filesystem diagnostics run.
#[test]
fn parse_doctor_args_defaults_to_current_directory() {
    assert_eq!(parse_doctor_args(&[]).expect("parse"), PathBuf::from("."));
}

/// Verifies doctor argument parsing rejects unsupported options.
///
/// Inputs:
/// - One unknown command-local flag.
///
/// Output:
/// - Stable usage error.
///
/// Transformation:
/// - Keeps doctor deterministic and project-dir only for the CLI.
#[test]
fn parse_doctor_args_rejects_unknown_option() {
    assert_eq!(
        parse_doctor_args(&["--json".to_string()]),
        Err("unknown terlc doctor option: --json".to_string())
    );
}

/// Verifies a VM-shaped project produces no doctor findings.
///
/// Inputs:
/// - Temporary project manifest and one Terlan source file.
///
/// Output:
/// - Empty findings list.
///
/// Transformation:
/// - Scans the project using the same filesystem path as the command without
///   requiring any compiler build output.
#[test]
fn doctor_project_accepts_clean_vm_project() {
    let root = doctor_test_dir("clean_vm_project");
    fs::create_dir_all(root.join("src/app")).expect("create src dir");
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.1\"\n\n[build]\nartifact = \"terlan-vm\"\n",
    )
    .expect("write manifest");
    fs::write(
        root.join("src/app/Main.terl"),
        "module app.Main.\n\npub main(): Unit ->\n    Unit.\n",
    )
    .expect("write source");

    let findings = doctor_project(&root).expect("doctor project");
    let _ = fs::remove_dir_all(&root);

    assert_eq!(findings, Vec::new());
}

#[test]
fn doctor_project_reports_invalid_manifest() {
    let root = doctor_test_dir("invalid_manifest");
    let path = root.join("terlan.toml");
    let source =
        "[package]\nname = \"app\"\nversion = \"0.0.1\"\n\n[build]\nartifact = \"unknown\"\n";
    fs::write(&path, source).unwrap();
    let findings = doctor_project(&root).expect("doctor project");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].code, "doctor_invalid_manifest");
    assert!(findings[0]
        .message
        .contains("unsupported [build] artifact `unknown`"));
    assert_eq!(fs::read_to_string(path).unwrap(), source);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn doctor_ignores_manifest_comments_and_unrelated_files() {
    let root = doctor_test_dir("valid_manifest");
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.0.1\"\n# artifact = \"unknown\"\n",
    )
    .unwrap();
    fs::write(root.join("sample.terl"), [0xff]).unwrap();
    assert!(doctor_project(&root).unwrap().is_empty());
    fs::remove_dir_all(root).unwrap();
}
