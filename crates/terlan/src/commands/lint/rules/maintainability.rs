use std::path::Path;

use super::super::diagnostic::{LintDiagnostic, Severity};

const DEBUG_CALL_RULE_ID: &str = "TL0904";
const DEBUG_CALL_RULE_NAME: &str = "maintainability.debug-call";
const SQL_LINE_WIDTH_RULE_ID: &str = "TL0907";
const SQL_LINE_WIDTH_RULE_NAME: &str = "maintainability.sql-line-width";
const SQL_MAX_LINE_WIDTH: usize = 100;

/// Builds diagnostics for unstructured debug calls left in production source.
pub(super) fn debug_call_diagnostics(path: &Path, source: &str) -> Vec<LintDiagnostic> {
    if is_test_source_path(path) {
        return Vec::new();
    }

    let mut diagnostics = Vec::new();
    let mut block = false;
    for (line_index, line) in source.lines().enumerate() {
        let Some(column) = first_unstructured_debug_call_column(line, &mut block) else {
            continue;
        };
        diagnostics.push(LintDiagnostic {
            path: path.to_path_buf(),
            line: line_index + 1,
            column,
            rule_id: DEBUG_CALL_RULE_ID,
            rule_name: DEBUG_CALL_RULE_NAME,
            severity: Severity::Warning,
            message: "debug-style calls in production source need structured logging or diagnostic intent",
            fix_available: false,
        });
    }

    diagnostics
}

/// Rejects embedded SQL lines that exceed the maintained source-width limit.
pub(super) fn sql_line_width_diagnostics(path: &Path, source: &str) -> Vec<LintDiagnostic> {
    let mut in_sql = false;
    let mut diagnostics = Vec::new();
    for (line_index, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if !in_sql && trimmed.contains("sql[") && trimmed.contains('{') {
            in_sql = true;
        }
        if in_sql && line.chars().count() > SQL_MAX_LINE_WIDTH {
            diagnostics.push(LintDiagnostic {
                path: path.to_path_buf(),
                line: line_index + 1,
                column: SQL_MAX_LINE_WIDTH + 1,
                rule_id: SQL_LINE_WIDTH_RULE_ID,
                rule_name: SQL_LINE_WIDTH_RULE_NAME,
                severity: Severity::Error,
                message: "embedded SQL lines must be wrapped to at most 100 columns",
                fix_available: false,
            });
        }
        if in_sql && trimmed.starts_with('}') {
            in_sql = false;
        }
    }
    diagnostics
}

fn is_test_source_path(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|part| part == "tests" || part == "test")
    }) || path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with("Test.terl"))
}

fn first_unstructured_debug_call_column(line: &str, block: &mut bool) -> Option<usize> {
    let mut first = None;
    // Continue scanning after the first finding so that a trailing block
    // comment carries over to the next line.
    for index in super::code_offsets(line, block) {
        if first.is_some() || line.as_bytes()[index] != b'(' {
            continue;
        }
        let prefix = line[..index].trim_end();
        let start = prefix
            .trim_end_matches(|ch: char| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')
            .len();
        if is_unstructured_debug_call(&prefix[start..]) {
            first = Some(start + 1);
        }
    }
    first
}

fn is_unstructured_debug_call(call_name: &str) -> bool {
    if call_name.starts_with("Logger.") || call_name.starts_with("Log.") {
        return false;
    }
    matches!(
        call_name.rsplit('.').next(),
        Some("debug" | "dbg" | "dump" | "inspect")
    )
}
