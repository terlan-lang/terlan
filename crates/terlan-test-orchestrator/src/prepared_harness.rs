//! Immutable handoff for the one Cargo-built compiler library harness.

use crate::cargo_harness_admission::DeclaredHarness;
use crate::execution_environment::ExecutionEnvironment;
use crate::file_identity;
use crate::report_file::ReportFile;
use crate::{prepare_terlan_harness, PhaseFailure};
use sha2::Sha256;
use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};
use terlan_process_owner::ProcessControl;

pub(super) const ENV: &str = "TERLAN_RUST_SUITE_PREPARED_HARNESS";
const MAX_EVIDENCE_BYTES: u64 = 1024 * 1024;
const PREPARATION_SECONDS: u64 = 600;

/// Builds once and publishes the source-bound declaration selected by Cargo.
pub(super) fn main(mut arguments: impl Iterator<Item = OsString>) -> ExitCode {
    let result = (|| {
        let destination = arguments
            .next()
            .ok_or("missing prepared harness destination")?;
        let inventory = match arguments.next().as_deref() {
            None => None,
            Some(flag) if flag == "--inventory" => {
                let path = arguments.next().ok_or("missing inventory destination")?;
                if path == destination || arguments.next().is_some() {
                    return Err("invalid prepared inventory arguments".into());
                }
                Some(path)
            }
            _ => return Err("unexpected prepared harness arguments".into()),
        };
        let environment = ExecutionEnvironment::capture_direct().map_err(detail)?;
        let control = ProcessControl::new(Duration::from_secs(PREPARATION_SECONDS));
        let declaration =
            prepare_terlan_harness(Path::new("cargo"), &environment, control, &mut |_| Ok(()))
                .map_err(detail)?;
        if let Some(path) = inventory {
            crate::test_inventory::publish_for_owners(
                &declaration.executable,
                Path::new(&path),
                &environment,
                control,
            )
            .map_err(detail)?;
        }
        publish(Path::new(&destination), &declaration)
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("[rust-test-suite] prepared harness: {error}");
            ExitCode::FAILURE
        }
    }
}

fn publish(path: &Path, declaration: &DeclaredHarness) -> Result<(), String> {
    let bytes =
        serde_json::to_vec_pretty(&declaration.json()).map_err(|error| error.to_string())?;
    let mut report = ReportFile::open_bounded(path, MAX_EVIDENCE_BYTES)?;
    report.publish(&bytes)
}

/// Re-admits the cached declaration against current sources without invoking Cargo.
pub(super) fn restore(
    path: &Path,
    root: &Path,
    control: ProcessControl<'_>,
) -> Result<DeclaredHarness, PhaseFailure> {
    let bytes = file_identity::read_hashed_file(
        path,
        &mut Sha256::default(),
        MAX_EVIDENCE_BYTES,
        control,
        Instant::now(),
    )?;
    if bytes.is_empty() {
        return Err(failure("prepared harness evidence is empty"));
    }
    let evidence = serde_json::from_slice(&bytes).map_err(failure)?;
    DeclaredHarness::restore_library(&evidence, root, control)
}

fn detail(error: PhaseFailure) -> String {
    format!("{}: {}", error.outcome, error.detail)
}

fn failure(detail: impl ToString) -> PhaseFailure {
    PhaseFailure {
        outcome: "prepared-harness-invalid",
        detail: detail.to_string(),
    }
}

#[cfg(test)]
#[path = "prepared_harness_test.rs"]
mod tests;
