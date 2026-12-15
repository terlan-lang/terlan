//! Cache only local findings. Provider selection depends on checked imports,
//! including transitive interfaces that may change outside the selected roots.

use std::path::Path;

use terlan_source_cache::{CacheStatus, DiskSourceCache, DiskSourceScan};

use super::{diagnostic::LintDiagnostic, rules};

pub(super) fn open_cache(directory: &Path) -> Option<DiskSourceCache> {
    DiskSourceCache::open(
        &directory.join("lint-local.sqlite3"),
        concat!(
            "lint-local-v1:",
            env!("TERLAN_CHECKED_FRONTEND_REVISION_SHA256"),
            ":",
            env!("TERLAN_LINT_REVISION_SHA256"),
            ":",
            env!("TERLAN_NATIVE_BUILD_POLICY_SHA256"),
        )
        .as_bytes(),
        16_384,
        32 * 1024 * 1024,
    )
}

pub(super) fn analyze(
    path: &Path,
    source: &str,
    only: &[String],
    scan: Option<&mut DiskSourceScan<'_>>,
) -> Result<(Vec<LintDiagnostic<String>>, CacheStatus), String> {
    let produce = || {
        let (local, index) = rules::local_diagnostics(path, source, only);
        let mut findings: Vec<_> = local.into_iter().map(LintDiagnostic::into_owned).collect();
        for finding in &mut findings {
            finding.path.clear();
        }
        Ok::<_, String>((findings, index))
    };
    let ((mut findings, position), status) = match scan {
        Some(scan) if only != ["TL0607"] => {
            // Test, std, script and generated-source rules use the input path.
            let mut context = path.as_os_str().as_encoded_bytes().to_vec();
            for id in only {
                context.push(0);
                context.extend_from_slice(id.as_bytes());
            }
            scan.get_or_try_insert(&context, source.as_bytes(), produce)?
        }
        _ => (produce()?, CacheStatus::Miss),
    };
    if position > findings.len() {
        return Err(format!(
            "invalid cached lint position for {}",
            path.display()
        ));
    }
    for finding in &mut findings {
        finding.path = path.to_owned();
    }
    if only.is_empty() || only.iter().any(|id| id == "TL0607") {
        let live = rules::receiver_imports(path, source);
        findings.splice(
            position..position,
            live.into_iter().map(LintDiagnostic::into_owned),
        );
    }
    // The combined binding analysis historically precedes other explicit
    // rules and retains source order within each function.
    if only.len() > 1 {
        let grouped = only.iter().any(|id| id == "TL0009") && only.iter().any(|id| id == "TL0010");
        findings.sort_by_key(|finding| {
            if grouped && matches!(finding.rule_id.as_str(), "TL0009" | "TL0010") {
                0
            } else {
                1 + only
                    .iter()
                    .position(|id| *id == finding.rule_id)
                    .unwrap_or(only.len())
            }
        });
    }
    Ok((findings, status))
}
