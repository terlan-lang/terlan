use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::diagnostic::{LintDiagnostic, Severity};
use actor_vm::actor_vm_diagnostics;
use complexity::{file_size_diagnostics, function_size_diagnostics, match_arm_size_diagnostics};
use consistency::{
    declaration_order_diagnostics, import_order_diagnostics, module_order_diagnostic,
    named_atom_literal_diagnostics, single_module_diagnostics, std_module_path_diagnostics,
};
pub(super) use consistency::{
    fix_receiver_capability_ownership, receiver_capability_ownership_diagnostics,
};
use generated::{
    generated_lint_suppression_diagnostics, generated_skip_manifest_diagnostics,
    generated_source_manifest_diagnostics,
};
use imports::{
    default_import_could_be_selected_diagnostics, duplicate_import_diagnostics,
    duplicate_selected_import_diagnostics, grouped_selected_import_diagnostics,
    import_sort_diagnostics, redundant_selected_qualifier_diagnostics,
    selected_import_sort_diagnostics, unused_module_import_diagnostics,
    unused_selected_import_diagnostics,
};
use maintainability::{debug_call_diagnostics, sql_line_width_diagnostics};
use naming::{
    binding_snake_case_diagnostics, case_underscore_collision_diagnostics,
    function_snake_case_diagnostics, type_upper_camel_diagnostics,
};
use readability::{
    boolean_heavy_branch_diagnostics, callback_name_diagnostics, deep_expression_diagnostics,
    doc_comment_spacing_diagnostics, function_reference_diagnostics,
    grouped_binding_and_function_reference_diagnostics, grouped_binding_diagnostics,
    public_docs_diagnostics, redundant_comment_diagnostics, unused_destructure_binding_diagnostics,
};
use targets::incompatible_std_target_import_diagnostics;
use test_rules::fake_test_diagnostics;

mod actor_vm;
mod complexity;
mod consistency;
mod generated;
mod imports;
mod maintainability;
mod naming;
mod readability;
mod targets;
mod test_rules;

pub(super) fn parse_lint_source(
    path: &Path,
    source: &str,
) -> crate::terlan_syntax::ebnf::EbnfCompileResult<crate::terlan_syntax::SyntaxModuleOutput> {
    if path.extension().and_then(|extension| extension.to_str()) == Some("terls") {
        crate::terlan_syntax::parse_script_as_syntax_output(
            source,
            &crate::formal_pipeline::script_module_name(path),
        )
    } else {
        crate::terlan_syntax::parse_module_as_syntax_output(source)
    }
}

const SEMICOLON_CHAIN_RULE_ID: &str = "TL0001";
const SEMICOLON_CHAIN_RULE_NAME: &str = "readability.semicolon-chain";

/// Applies only safe source-text fixes.
pub(super) fn apply_safe_fixes(
    paths: &[PathBuf],
    only_rules: &[String],
) -> Result<(), SafeFixError> {
    for path in paths {
        let source = fs::read_to_string(path).map_err(|source| SafeFixError {
            operation: "read",
            path: path.clone(),
            source,
        })?;
        let fix_all = only_rules.is_empty();
        let mut fixed = source.clone();
        if fix_all || only_rules.iter().any(|rule| rule == "TL0001") {
            fixed = fix_semicolon_chains(&fixed);
        }
        if fix_all || only_rules.iter().any(|rule| rule == "TL0507") {
            fixed = fix_receiver_capability_ownership(path, &fixed);
        }
        if fixed != source {
            fs::write(path, fixed).map_err(|source| SafeFixError {
                operation: "write",
                path: path.clone(),
                source,
            })?;
        }
    }
    Ok(())
}

/// Filesystem failure produced while applying a source-preserving lint fix.
#[derive(Debug)]
pub(super) struct SafeFixError {
    operation: &'static str,
    path: PathBuf,
    source: io::Error,
}

impl fmt::Display for SafeFixError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "failed to {} {}: {}",
            self.operation,
            self.path.display(),
            self.source
        )
    }
}

impl std::error::Error for SafeFixError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Run source-local rules in their established reporting order. Reserve the
/// position of TL0607 for live provider resolution after any cache hit.
pub(super) fn local_diagnostics(
    path: &Path,
    source: &str,
    only: &[String],
) -> (Vec<LintDiagnostic>, usize) {
    let selected = |id: &str| only.is_empty() || only.iter().any(|rule| rule == id);
    let mut diagnostics = Vec::new();
    macro_rules! inspect {
        ($id:literal, $rule:ident) => {
            if selected($id) {
                diagnostics.extend($rule(path, source));
            }
        };
    }
    if selected(SEMICOLON_CHAIN_RULE_ID) {
        diagnostics.extend(
            source
                .lines()
                .enumerate()
                .filter_map(|(line, text)| semicolon_chain_diagnostic(path, line, text)),
        );
    }
    inspect!("TL0901", function_size_diagnostics);
    inspect!("TL0903", match_arm_size_diagnostics);
    inspect!("TL0902", file_size_diagnostics);
    if selected("TL0905") || selected("TL0906") {
        diagnostics.extend(
            actor_vm_diagnostics(path, source)
                .into_iter()
                .filter(|d| selected(d.rule_id)),
        );
    }
    inspect!("TL0904", debug_call_diagnostics);
    inspect!("TL0907", sql_line_width_diagnostics);
    inspect!("TL0501", module_order_diagnostic);
    inspect!("TL0502", import_order_diagnostics);
    inspect!("TL0503", single_module_diagnostics);
    inspect!("TL0504", declaration_order_diagnostics);
    inspect!("TL0505", std_module_path_diagnostics);
    inspect!("TL0506", named_atom_literal_diagnostics);
    inspect!("TL0507", receiver_capability_ownership_diagnostics);
    inspect!("TL0002", deep_expression_diagnostics);
    match (selected("TL0009"), selected("TL0010")) {
        (true, true) => {
            let mut both = grouped_binding_and_function_reference_diagnostics(path, source);
            if only.is_empty() {
                both.sort_by_key(|finding| finding.rule_id);
            }
            diagnostics.extend(both);
        }
        (true, false) => diagnostics.extend(grouped_binding_diagnostics(path, source)),
        (false, true) => diagnostics.extend(function_reference_diagnostics(path, source)),
        _ => {}
    }
    inspect!("TL0003", callback_name_diagnostics);
    inspect!("TL0004", unused_destructure_binding_diagnostics);
    inspect!("TL0005", redundant_comment_diagnostics);
    inspect!("TL0006", public_docs_diagnostics);
    inspect!("TL0007", doc_comment_spacing_diagnostics);
    inspect!("TL0008", boolean_heavy_branch_diagnostics);
    if ["TL0401", "TL0402", "TL0403", "TL0404"]
        .into_iter()
        .any(selected)
    {
        diagnostics.extend(
            fake_test_diagnostics(path, source)
                .into_iter()
                .filter(|d| selected(d.rule_id)),
        );
    }
    inspect!("TL0601", duplicate_import_diagnostics);
    inspect!("TL0602", duplicate_selected_import_diagnostics);
    inspect!("TL0603", import_sort_diagnostics);
    inspect!("TL0604", selected_import_sort_diagnostics);
    inspect!("TL0605", grouped_selected_import_diagnostics);
    inspect!("TL0606", unused_selected_import_diagnostics);
    let receiver_index = diagnostics.len();
    inspect!("TL0608", redundant_selected_qualifier_diagnostics);
    inspect!("TL0609", default_import_could_be_selected_diagnostics);
    inspect!("TL0301", function_snake_case_diagnostics);
    inspect!("TL0302", type_upper_camel_diagnostics);
    inspect!("TL0303", case_underscore_collision_diagnostics);
    inspect!("TL0304", binding_snake_case_diagnostics);
    inspect!("TL0804", generated_source_manifest_diagnostics);
    inspect!("TL0805", generated_lint_suppression_diagnostics);
    inspect!("TL0806", generated_skip_manifest_diagnostics);
    inspect!("TL0702", incompatible_std_target_import_diagnostics);
    (diagnostics, receiver_index)
}

pub(super) fn receiver_imports(path: &Path, source: &str) -> Vec<LintDiagnostic> {
    unused_module_import_diagnostics(path, source)
}

#[cfg(test)]
pub(super) fn lint_source(path: &Path, source: &str) -> Vec<LintDiagnostic<String>> {
    lint_source_only_many(path, source, &[])
}

#[cfg(test)]
pub(super) fn lint_source_only(
    path: &Path,
    source: &str,
    rule_id: &str,
) -> Vec<LintDiagnostic<String>> {
    lint_source_only_many(path, source, &[rule_id.into()])
}

#[cfg(test)]
pub(super) fn lint_source_only_many(
    path: &Path,
    source: &str,
    rules: &[String],
) -> Vec<LintDiagnostic<String>> {
    super::incremental::analyze(path, source, rules, None)
        .unwrap()
        .0
}

/// Yield code offsets at UTF-8 character boundaries, skipping strings and
/// comments. A whole-file caller carries block comments across lines.
fn code_offsets<'a>(line: &'a str, block: &'a mut bool) -> impl Iterator<Item = usize> + 'a {
    let mut chars = line.char_indices().peekable();
    let mut quoted = false;
    std::iter::from_fn(move || {
        while let Some((at, ch)) = chars.next() {
            if *block {
                if ch == '*' && chars.next_if(|&(_, next)| next == '/').is_some() {
                    *block = false;
                }
            } else if quoted {
                match ch {
                    '\\' => {
                        chars.next();
                    }
                    '"' => quoted = false,
                    _ => {}
                }
            } else if ch == '"' {
                quoted = true;
            } else if ch == '/' && chars.next_if(|&(_, next)| next == '*').is_some() {
                *block = true;
            } else if ch == '/' && chars.peek().is_some_and(|&(_, next)| next == '/') {
                return None;
            } else {
                return Some(at);
            }
        }
        None
    })
    .fuse()
}

/// Builds a diagnostic for one dense semicolon chain line.
fn semicolon_chain_diagnostic(
    path: &Path,
    line_index: usize,
    line: &str,
) -> Option<LintDiagnostic> {
    let column = line.find(';')? + 1;
    if !has_semicolon_chain(line) {
        return None;
    }

    Some(LintDiagnostic {
        path: path.to_path_buf(),
        line: line_index + 1,
        column,
        rule_id: SEMICOLON_CHAIN_RULE_ID,
        rule_name: SEMICOLON_CHAIN_RULE_NAME,
        severity: Severity::Warning,
        message: "split dense semicolon expression chains into one expression per line",
        fix_available: can_fix_semicolon_chain(line),
    })
}

/// Returns whether a line contains a dense same-line semicolon chain.
fn has_semicolon_chain(line: &str) -> bool {
    if line.trim_start().starts_with("//") || line.trim_start().starts_with('*') {
        return false;
    }
    semicolon_split_parts(line)
        .is_some_and(|parts| parts.len() > 1 && parts.iter().all(|part| !part.trim().is_empty()))
}

/// Returns whether a semicolon chain can be rewritten by source text alone.
fn can_fix_semicolon_chain(line: &str) -> bool {
    semicolon_split_parts(line)
        .is_some_and(|parts| parts.len() > 1 && parts.iter().all(|part| !part.trim().is_empty()))
}

/// Rewrites simple same-line semicolon chains into one expression per line.
pub(super) fn fix_semicolon_chains(source: &str) -> String {
    let mut output = String::new();
    for segment in source.split_inclusive('\n') {
        let (line, newline) = segment
            .strip_suffix('\n')
            .map_or((segment, ""), |line| (line, "\n"));
        if can_fix_semicolon_chain(line) {
            output.push_str(&split_semicolon_chain_line(line));
            output.push_str(newline);
        } else {
            output.push_str(segment);
        }
    }
    output
}

/// Splits one safe semicolon-chain line while preserving indentation.
fn split_semicolon_chain_line(line: &str) -> String {
    let indent_len = line.len() - line.trim_start().len();
    let indent = &line[..indent_len];
    let parts = semicolon_split_parts(line)
        .unwrap_or_else(|| vec![line])
        .into_iter()
        .filter_map(|part| {
            let trimmed = part.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        })
        .collect::<Vec<_>>();
    let last_index = parts.len().saturating_sub(1);

    parts
        .iter()
        .enumerate()
        .map(|(index, part)| {
            if index == last_index {
                format!("{indent}{part}")
            } else {
                format!("{indent}{part};")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Splits a line by semicolons that are outside strings and comments.
fn semicolon_split_parts(line: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut saw_semicolon = false;

    let mut chars = line.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }

        if ch == '"' {
            in_string = true;
            continue;
        }

        if ch == '/' && chars.peek().is_some_and(|(_, next)| *next == '/') {
            return None;
        }

        if ch == ';' {
            saw_semicolon = true;
            parts.push(&line[start..index]);
            start = index + ch.len_utf8();
        }
    }

    if !saw_semicolon || in_string {
        return None;
    }

    parts.push(&line[start..]);
    Some(parts)
}
