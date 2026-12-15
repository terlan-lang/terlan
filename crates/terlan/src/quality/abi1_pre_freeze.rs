use std::fs;
use std::path::Path;

use crate::terlan_quality::QualityResult;

const FORBIDDEN_SOURCE_FRAGMENTS: &[(&str, &[&str])] = &[
    (
        "crates/terlan/src/runtime/native_boundary/mod.rs",
        &[
            "#![allow(unsafe_code)]",
            "#![allow(unsafe_op_in_unsafe_fn)]",
        ],
    ),
    (
        "crates/terlan/src/runtime/native_boundary/capability_sandbox.rs",
        &["trusted_in_shard", "trusted-in-shard"],
    ),
    (
        "crates/terlan/src/runtime/native_boundary/worker.rs",
        &[
            "extern \"C\"",
            "std::mem::transmute",
            "std::ptr::from_raw_parts",
        ],
    ),
];

/// Summary of the ABI 1 pre-freeze contract checks performed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Abi1PreFreezeSummary {
    /// Number of contract-owner files inspected.
    pub file_count: usize,
    /// Number of forbidden implementation shortcuts checked.
    pub forbidden_fragment_count: usize,
}

/// Checks for unsafe shortcuts at the ABI boundary. Make runs the behavioral tests.
pub fn run_abi1_pre_freeze(root: &Path) -> QualityResult<Abi1PreFreezeSummary> {
    let mut diagnostics = Vec::new();
    let mut forbidden_fragment_count = 0;
    for (path, fragments) in FORBIDDEN_SOURCE_FRAGMENTS {
        let text = read(root, path, &mut diagnostics);
        forbidden_fragment_count += fragments.len();
        if let Some(text) = text {
            for fragment in *fragments {
                if text.contains(fragment) {
                    diagnostics.push(format!("{path}: forbidden ABI 1 shortcut `{fragment}`"));
                }
            }
        }
    }

    if !diagnostics.is_empty() {
        return Err(render_failure(&diagnostics));
    }

    Ok(Abi1PreFreezeSummary {
        file_count: FORBIDDEN_SOURCE_FRAGMENTS.len(),
        forbidden_fragment_count,
    })
}

fn read(root: &Path, path: &str, diagnostics: &mut Vec<String>) -> Option<String> {
    match fs::read_to_string(root.join(path)) {
        Ok(text) => Some(text),
        Err(error) => {
            diagnostics.push(format!("{path}: failed to read ABI 1 owner: {error}"));
            None
        }
    }
}

fn render_failure(diagnostics: &[String]) -> String {
    let mut message = String::from("[abi1-pre-freeze] failures:");
    for diagnostic in diagnostics {
        message.push_str("\n  - ");
        message.push_str(diagnostic);
    }
    message
}

#[cfg(test)]
#[path = "abi1_pre_freeze_test.rs"]
mod abi1_pre_freeze_test;
