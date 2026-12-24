use std::path::Path;

use super::manifest::{TestRunReport, TestRunResult, TestRunStatus};
use super::DiscoveredTest;
use crate::vm::execution_shard_process::{run_test_suite, ShardTestEntry, ShardTestSuiteRequest};

/// Executes selected tests in one child-owned native execution shard.
pub(super) fn run_discovered_terlan_vm_tests(
    module_name: &str,
    tests: &[DiscoveredTest],
    native_image: Option<&Path>,
    native_helper_environment: &[(String, std::path::PathBuf)],
    benchmark: Option<(usize, usize)>,
    capture_case_entries: bool,
    timing_origin_ms: Option<u64>,
) -> Result<TestRunReport, String> {
    let native_image = native_image.ok_or_else(|| {
        format!(
            "error[test.aot_required]: test module `{module_name}` did not produce a native image; runtime CoreIR interpretation has been removed"
        )
    })?;
    let entries = tests
        .iter()
        .map(|test| ShardTestEntry {
            assertion_entry: format!(
                "{module_name}.{}",
                crate::compiler::native_ir::test_assertion_entry(&test.name)
            ),
            fallback_entry: format!("{module_name}.{}", test.name),
        })
        .collect();
    let report = run_test_suite(ShardTestSuiteRequest {
        image: native_image.to_path_buf(),
        entries,
        helper_environment: native_helper_environment.to_vec(),
        benchmark,
        capture_case_entries,
        timing_origin_ms,
    })?;
    if report.cases.len() != tests.len() {
        return Err(format!(
            "error[execution_shard.test_report]: child returned {} cases for {} requested tests",
            report.cases.len(),
            tests.len()
        ));
    }

    let mut passed = 0usize;
    let mut failed = 0usize;
    let results = tests
        .iter()
        .zip(report.cases)
        .map(|(test, case)| {
            let status = if case.message.is_some() {
                failed += 1;
                TestRunStatus::Failed
            } else {
                passed += 1;
                TestRunStatus::Passed
            };
            TestRunResult {
                entered_native_callables: case.entered_native_callables,
                name: test.name.clone(),
                kind: test.kind,
                status,
                message: case.message,
                execution_nanoseconds: case.execution_nanoseconds,
                benchmark_samples: case.benchmark_samples,
                benchmark_min_nanoseconds: case.benchmark_min_nanoseconds,
                benchmark_p95_nanoseconds: case.benchmark_p95_nanoseconds,
                span_start: test.span_start,
                span_end: test.span_end,
            }
        })
        .collect();

    Ok(TestRunReport {
        native_image_digest: Some(report.native_image_digest),
        passed,
        failed,
        results,
        covered_callables: report.covered_callables,
    })
}
