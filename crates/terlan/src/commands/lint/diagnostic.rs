use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A stable lint finding emitted by `terlc lint`.
///
/// Inputs:
/// - Source path, line/column coordinates, and rule-owned message metadata.
///
/// Output:
/// - Human-readable diagnostics with stable rule IDs and fix markers.
///
/// Transformation:
/// - Keeps command output independent from internal parser data structures so
///   lint can start with source-text rules before semantic rules are added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct LintDiagnostic<S = &'static str> {
    #[serde(skip)]
    pub(super) path: PathBuf,
    pub(super) line: usize,
    pub(super) column: usize,
    pub(super) rule_id: S,
    pub(super) rule_name: S,
    pub(super) severity: Severity,
    pub(super) message: S,
    pub(super) fix_available: bool,
}

impl LintDiagnostic {
    /// Own the rule text for disk reuse. The calling scan supplies the path.
    pub(super) fn into_owned(self) -> LintDiagnostic<String> {
        LintDiagnostic {
            path: self.path,
            line: self.line,
            column: self.column,
            rule_id: self.rule_id.into(),
            rule_name: self.rule_name.into(),
            severity: self.severity,
            message: self.message.into(),
            fix_available: self.fix_available,
        }
    }
}

/// Lint diagnostic severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Severity {
    Error,
    Warning,
    Suggestion,
}

impl Severity {
    /// Returns the public diagnostic severity label.
    fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Suggestion => "suggestion",
        }
    }
}

/// Renders one diagnostic in the stable text format.
pub(super) fn render_diagnostic<S: std::fmt::Display>(diagnostic: &LintDiagnostic<S>) -> String {
    let fix = if diagnostic.fix_available {
        " [fix available]"
    } else {
        ""
    };
    format!(
        "{}:{}:{}: {}[{}:{}]: {}{}",
        diagnostic.path.display(),
        diagnostic.line,
        diagnostic.column,
        diagnostic.severity.as_str(),
        diagnostic.rule_id,
        diagnostic.rule_name,
        diagnostic.message,
        fix
    )
}
