//! Report file and environment helpers for the HTTP AOT benchmark.

use std::env;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use super::{sha256, HttpPerformanceReport};

/// Computes the digest of one compiler or report file.
pub(super) fn sha256_file(path: &Path) -> Result<String, String> {
    read_file(path).map(|bytes| sha256(&bytes))
}

/// Reads one required file with path-aware diagnostics.
pub(super) fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|error| format!("failed to read `{}`: {error}", path.display()))
}

/// Parses one typed lane report.
pub(super) fn parse_report(path: &Path, bytes: &[u8]) -> Result<HttpPerformanceReport, String> {
    serde_json::from_slice(bytes)
        .map_err(|error| format!("failed to parse `{}`: {error}", path.display()))
}

/// Writes one pretty JSON report after creating its parent directory.
pub(super) fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create `{}`: {error}", parent.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("failed to serialize HTTP benchmark report: {error}"))?;
    fs::write(path, bytes).map_err(|error| format!("failed to write `{}`: {error}", path.display()))
}

/// Reads a positive integer environment option or returns its default.
pub(super) fn read_positive_env(name: &str, default: usize) -> usize {
    env::var(name)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

pub(super) fn read_nonnegative_env(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(default)
}

/// Returns the current Unix timestamp in seconds.
pub(super) fn unix_timestamp_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Returns the current Unix timestamp in nanoseconds for unique paths.
pub(super) fn unix_timestamp_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}
