use std::fs;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::process::ExitCode;

mod diagnostic;
mod documentation;
mod incremental;
use crate::CliState;
use documentation::Visibility;
mod paths;
mod rules;

use diagnostic::{render_diagnostic, LintDiagnostic};
use paths::collect_lint_paths;
use rules::apply_safe_fixes;

#[cfg(test)]
use rules::{fix_semicolon_chains, lint_source};

/// Executes the `lint` CLI command.
///
/// Inputs:
/// - `args`: command-local arguments after the `lint` verb.
///
/// Output:
/// - Success when no diagnostics remain.
/// - Exit code `1` when diagnostics are reported or a filesystem operation
///   fails.
/// - Exit code `2` for malformed command arguments.
///
/// Transformation:
/// - Walks one or more files or directories for Terlan sources, deduplicates
///   overlapping inputs, emits stable rule diagnostics, and applies only
///   narrow source-preserving fixes when `--fix` is requested.
pub(crate) fn run_with_state(args: &[String], state: &CliState) -> ExitCode {
    let options = match parse_args(args) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            eprintln!(
                "usage: terlc lint [--fix] [--only <rule-id>]... [--visibility public|all] <file.terl|file.terls|dir>..."
            );
            return ExitCode::from(2);
        }
    };

    match run_lint_rules_many(
        &options.paths,
        options.fix,
        &options.only_rules,
        options.visibility,
        state,
    ) {
        Ok(diagnostics) if diagnostics.is_empty() => ExitCode::SUCCESS,
        Ok(diagnostics) => {
            for diagnostic in diagnostics {
                eprintln!("{}", render_diagnostic(&diagnostic));
            }
            ExitCode::from(1)
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
fn run(args: &[String]) -> ExitCode {
    run_with_state(args, &CliState::default())
}

/// Parsed lint command options.
struct LintOptions {
    fix: bool,
    only_rules: Vec<String>,
    paths: Vec<PathBuf>,
    visibility: Visibility,
}

/// Parses command-local lint arguments.
fn parse_args(args: &[String]) -> Result<LintOptions, String> {
    let mut fix = false;
    let mut visibility = None;
    let mut only_rules = Vec::new();
    let mut paths = Vec::new();

    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--fix" => fix = true,
            "--visibility" => {
                if visibility.is_some() {
                    return Err("duplicate --visibility".into());
                }
                visibility = Some(match args.next().map(String::as_str) {
                    Some("public") => Visibility::Public,
                    Some("all") => Visibility::All,
                    _ => return Err("expected --visibility public or all".into()),
                });
            }
            "--only" => {
                let rule_id = args
                    .next()
                    .ok_or_else(|| "missing rule ID after --only".to_string())?;
                if !only_rules.contains(rule_id) {
                    only_rules.push(rule_id.clone());
                }
            }
            flag if flag.starts_with('-') => return Err(format!("unknown lint option: {flag}")),
            _ => paths.push(PathBuf::from(arg)),
        }
    }

    for rule_id in &only_rules {
        if !KNOWN_RULE_IDS.contains(&rule_id.as_str()) {
            return Err(format!("unknown lint rule ID: {rule_id}"));
        }
    }

    if visibility.is_some() && only_rules != ["TL0006"] {
        return Err("--visibility requires --only TL0006".into());
    }
    match paths.is_empty() {
        false => Ok(LintOptions {
            fix,
            only_rules,
            paths,
            visibility: visibility.unwrap_or_default(),
        }),
        true => Err("missing path argument".to_string()),
    }
}

const KNOWN_RULE_IDS: &[&str] = &[
    "TL0001", "TL0002", "TL0003", "TL0004", "TL0005", "TL0006", "TL0007", "TL0008", "TL0009",
    "TL0010", "TL0101", "TL0201", "TL0301", "TL0302", "TL0303", "TL0304", "TL0401", "TL0402",
    "TL0403", "TL0404", "TL0501", "TL0502", "TL0503", "TL0504", "TL0505", "TL0506", "TL0507",
    "TL0601", "TL0602", "TL0603", "TL0604", "TL0605", "TL0606", "TL0607", "TL0608", "TL0609",
    "TL0701", "TL0702", "TL0801", "TL0804", "TL0805", "TL0806", "TL0901", "TL0902", "TL0903",
    "TL0904", "TL0905", "TL0906", "TL0907", "TL1001", "TL1003",
];

/// Runs lint analysis and optional safe fixes over one path.
#[cfg(test)]
fn run_lint(root: &Path, fix: bool) -> Result<Vec<LintDiagnostic<String>>, String> {
    run_lint_selected(root, fix, None)
}

#[cfg(test)]
fn run_lint_selected(
    root: &Path,
    fix: bool,
    only_rule: Option<&str>,
) -> Result<Vec<LintDiagnostic<String>>, String> {
    run_lint_selected_many(&[root.to_path_buf()], fix, only_rule)
}

#[cfg(test)]
fn run_lint_selected_many(
    roots: &[PathBuf],
    fix: bool,
    only_rule: Option<&str>,
) -> Result<Vec<LintDiagnostic<String>>, String> {
    let only_rules = only_rule
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    run_lint_rules_many(
        roots,
        fix,
        &only_rules,
        Visibility::Public,
        &CliState::default(),
    )
}

fn run_lint_rules_many(
    roots: &[PathBuf],
    fix: bool,
    only_rules: &[String],
    visibility: Visibility,
    state: &CliState,
) -> Result<Vec<LintDiagnostic<String>>, String> {
    let started = std::time::Instant::now();
    let mut paths = Vec::new();
    for root in roots {
        paths.extend(collect_lint_paths(root)?);
    }
    paths.sort();
    paths.dedup();
    if fix {
        apply_safe_fixes(&paths, only_rules).map_err(|error| error.to_string())?;
    }

    let docs_only = only_rules == ["TL0006"];
    let cache = state
        .incremental
        .then(|| {
            let directory = state
                .cache_dir
                .clone()
                .unwrap_or_else(|| state.out_dir.join(".terlan"));
            if docs_only {
                documentation::open_cache(&directory)
            } else {
                incremental::open_cache(&directory)
            }
        })
        .flatten();
    let mut scan = cache.as_ref().map(|cache| cache.scan());
    let mut diagnostics = Vec::new();
    let total = paths.len();
    let mut hits = 0;
    let mut last = std::time::Instant::now();
    if state.timings {
        eprintln!(
            "lint phase=discovery files={total} elapsed_ms={}",
            started.elapsed().as_millis()
        );
    }
    for (index, path) in paths.into_iter().enumerate() {
        let source = fs::read_to_string(&path)
            .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
        let (findings, status) = if docs_only {
            let (findings, status) =
                documentation::audit(&path, &source, visibility, scan.as_mut())?;
            (
                findings
                    .into_iter()
                    .map(LintDiagnostic::into_owned)
                    .collect(),
                status,
            )
        } else {
            incremental::analyze(&path, &source, only_rules, scan.as_mut())?
        };
        if status == terlan_source_cache::CacheStatus::Hit {
            hits += 1;
        }
        diagnostics.extend(findings);
        if last.elapsed().as_secs() >= 5 {
            let done = index + 1;
            eprintln!(
                "lint phase=analysis complete={done} remaining={} reused={hits} file={}",
                total - done,
                path.display()
            );
            last = std::time::Instant::now();
        }
    }
    if let Some(scan) = scan {
        scan.finish();
    }
    if state.timings {
        eprintln!(
            "lint phase=complete files={total} reused={hits} findings={} elapsed_ms={}",
            diagnostics.len(),
            started.elapsed().as_millis()
        );
    }
    Ok(diagnostics)
}

#[cfg(test)]
#[path = "lint_test.rs"]
mod lint_test;
