mod arguments;
#[cfg(test)]
mod assertion_diagnostics_test;
mod batch;
mod coverage;
mod discovery;
mod execution;
#[cfg(test)]
mod language_feature_full_coverage_test;
mod manifest;
mod manifest_evidence;
#[cfg(test)]
mod manifest_evidence_test;
mod planning_facts;
mod project_closure;
mod project_context;
mod style;
mod suite;
#[cfg(test)]
mod test_shape_import_test;
mod vm_runner;
mod wasm;

#[cfg(test)]
#[path = "test_command_test.rs"]
#[cfg(test)]
mod test_command_test;

pub(crate) use execution::run;

use arguments::{TestArgs, TEST_SOURCE_PATTERN_DESCRIPTION};
use discovery::{discover_tests, select_tests, DiscoveredTest};
use execution::print_runtime_test_report;
use manifest::{
    write_test_manifest, write_test_result_manifest, TestRunReport, TestRunResult, TestRunStatus,
};
use project_context::{
    collect_test_files, is_test_source_path, prepare_test_project_context,
    test_target_profile_options,
};
use style::TestOutputStyle;
