//! One bounded temporary namespace for the complete Rust validation suite.

use crate::execution_environment::ExecutionEnvironment;
use crate::PhaseFailure;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) struct SuiteTemporaryRoot(PathBuf);

impl SuiteTemporaryRoot {
    pub(super) fn create(environment: &ExecutionEnvironment) -> Result<Self, PhaseFailure> {
        let temporary = environment
            .value("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let repository = std::env::current_dir().map_err(failure)?;
        let identity = crate::file_identity::hex(Sha256::new_with_prefix(
            repository.as_os_str().as_encoded_bytes(),
        ));
        let scope = environment
            .value(crate::phase_plan::SUITE_SCOPE_ENV)
            .and_then(|value| value.into_string().ok())
            .filter(|value| {
                !value.is_empty()
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
            .unwrap_or_else(|| "complete".to_string());
        let root = temporary.join(format!(
            "terlan-rust-test-suite-{}-{scope}",
            &identity[..12]
        ));
        if root.exists() {
            fs::remove_dir_all(&root).map_err(failure)?;
        }
        fs::create_dir_all(&root).map_err(failure)?;
        Ok(Self(root))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for SuiteTemporaryRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn failure(error: std::io::Error) -> PhaseFailure {
    PhaseFailure {
        outcome: "temporary-root-failed",
        detail: error.to_string(),
    }
}

#[test]
fn suite_temporary_root_replaces_ambient_paths_and_retires_contents() {
    let fixture = std::env::temp_dir().join(format!(
        "terlan-suite-temporary-root-{}",
        std::process::id()
    ));
    let temporary_parent = fixture.join("ambient-tmp");
    fs::create_dir_all(&temporary_parent).unwrap();
    let environment = ExecutionEnvironment::from_entries(
        [("TMPDIR".into(), temporary_parent.as_os_str().to_owned())],
        &fixture,
    )
    .unwrap();
    let temporary = SuiteTemporaryRoot::create(&environment).unwrap();
    let path = temporary.path().to_path_buf();
    fs::write(path.join("artifact"), b"temporary").unwrap();
    let environment = environment.with_temporary_root(&path);
    assert_eq!(
        environment.value("TMPDIR").as_deref(),
        Some(temporary_parent.as_os_str())
    );
    let ordinary = environment.test_command(Path::new("ordinary-child"));
    assert_eq!(
        crate::execution_environment::command_value(&ordinary, "TMPDIR").as_deref(),
        Some(temporary_parent.as_os_str())
    );
    let command = environment.temporary_test_command(Path::new("test-child"));
    for key in ["TMPDIR", "TMP", "TEMP"] {
        assert_eq!(
            crate::execution_environment::command_value(&command, key).as_deref(),
            Some(path.as_os_str())
        );
    }
    drop(temporary);
    assert!(!path.exists());
    fs::remove_dir_all(fixture).unwrap();
}
