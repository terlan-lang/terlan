use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::terlan_syntax::{
    format_script_source, format_source_module_migrating_repeated_lets,
    format_validated_source_module, migrate_repeated_let_source, REPEATED_LET_BINDING_DIAGNOSTIC,
};

/// Executes the `fmt` CLI command.
///
/// Inputs:
/// - `args`: command-local arguments after the `fmt` verb.
///
/// Output:
/// - `ExitCode::SUCCESS` when the input file or directory can be formatted.
/// - `ExitCode::from(2)` when the command arguments are malformed.
/// - `ExitCode::from(1)` when reading/parsing fails.
///
/// Transformation:
/// - Reads a file path or walks a directory for `.terl` sources,
///   parses each once as a module, validates
///   the tree through formal syntax output, then prints single-file output,
///   rewrites an explicitly requested single file, or rewrites directory-mode
///   files in place.
pub(crate) fn run(args: &[String]) -> ExitCode {
    let (mode, paths) = match args {
        [path] => (FormatMode::WriteOrPrint, std::slice::from_ref(path)),
        [flag, paths @ ..] if flag == "--write" && !paths.is_empty() => (FormatMode::Write, paths),
        [flag, paths @ ..] if flag == "--check" && !paths.is_empty() => (FormatMode::Check, paths),
        [flag, path] if flag == "--migrate-repeated-lets" => {
            (FormatMode::MigrateRepeatedLets, std::slice::from_ref(path))
        }
        _ => {
            eprintln!("missing path argument or unsupported path count");
            crate::print_usage();
            return ExitCode::from(2);
        }
    };

    if mode == FormatMode::MigrateRepeatedLets {
        return migrate_repeated_lets_path(Path::new(&paths[0]));
    }

    if paths.iter().any(String::is_empty) {
        eprintln!("missing path argument or unsupported path count");
        crate::print_usage();
        return ExitCode::from(2);
    }

    if mode == FormatMode::Check {
        return check_paths(paths);
    }

    let mut outcome = ExitCode::SUCCESS;
    for path in paths {
        let result = format_path(path, mode);
        if result != ExitCode::SUCCESS {
            outcome = result;
        }
    }
    outcome
}

/// Formats one command input while the caller retains ownership of a shared
/// formatter process. Aggregate check/write invocations use this boundary to
/// avoid reparsing command options and restarting the compiler for every root.
fn format_path(path: &str, mode: FormatMode) -> ExitCode {
    let path_ref = Path::new(path);
    if path_ref.is_dir() {
        return format_directory(path_ref);
    }

    let source = match crate::support::read_file(path) {
        Ok(source) => source,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    match parse_source(path, &source) {
        Ok(formatted) => match mode {
            FormatMode::Write => match fs::write(path_ref, formatted) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("failed to write {}: {error}", path_ref.display());
                    ExitCode::from(1)
                }
            },
            FormatMode::WriteOrPrint => {
                print!("{formatted}");
                ExitCode::SUCCESS
            }
            FormatMode::Check | FormatMode::MigrateRepeatedLets => {
                unreachable!("handled before formatting")
            }
        },
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FormatMode {
    WriteOrPrint,
    Write,
    Check,
    MigrateRepeatedLets,
}

/// Keep argument order, including repeated paths and interleaved directories.
/// Only read-only checks run concurrently. Writes can alias later inputs.
fn check_paths(mut paths: &[String]) -> ExitCode {
    let mut outcome = ExitCode::SUCCESS;
    while !paths.is_empty() {
        let count = paths
            .iter()
            .take_while(|path| !Path::new(path).is_dir())
            .count();
        let result = if count == 0 {
            let directory = Path::new(&paths[0]);
            paths = &paths[1..];
            collect_format_paths(directory).and_then(|files| check_files(&files, true))
        } else {
            let (files, rest) = paths.split_at(count);
            paths = rest;
            check_files(files, false)
        };
        match result {
            Ok(true) => {}
            Ok(false) => outcome = ExitCode::FAILURE,
            Err(error) => {
                eprintln!("{error}");
                outcome = ExitCode::FAILURE;
            }
        }
    }
    outcome
}

/// Workers retain only a difference flag or a diagnostic, never a formatted
/// project. Directory checks report the first read or parse failure before
/// reporting differences. Explicit lists report every diagnostic in order.
fn check_files(paths: &[impl AsRef<Path>], directory: bool) -> Result<bool, String> {
    let mut canonical = true;
    let mut differences = Vec::new();
    for batch in paths.chunks(256) {
        let mut checks: Vec<_> = batch
            .iter()
            .map(|path| (path.as_ref(), Ok(false)))
            .collect();
        crate::compiler_workers::for_each_mut("fmt", &mut checks, 4, |(path, result)| {
            *result = if directory {
                directory_change(path).map(|change| change.is_some())
            } else {
                let name = path.to_string_lossy();
                crate::support::read_file(&name)
                    .map_err(|error| error.to_string())
                    .and_then(|source| parse_source(&name, &source).map(|text| text != source))
            };
            Ok(())
        })?;
        for (path, result) in checks {
            match result {
                Ok(false) => continue,
                Ok(true) if directory => differences.push(path),
                Ok(true) => eprintln!("would reformat: {}", path.display()),
                Err(error) if directory => return Err(error),
                Err(error) => eprintln!("{error}"),
            }
            canonical = false;
        }
    }
    for path in differences {
        eprintln!("would reformat: {}", path.display());
    }
    Ok(canonical)
}

fn migrate_repeated_lets_path(path: &Path) -> ExitCode {
    if path.is_dir() {
        let paths = match collect_format_paths(path) {
            Ok(paths) => paths,
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
        };
        let mut skipped = 0usize;
        for source_path in paths {
            if source_path
                .extension()
                .and_then(|extension| extension.to_str())
                != Some("terl")
            {
                continue;
            }
            let source = match fs::read_to_string(&source_path) {
                Ok(source) => source,
                Err(error) => {
                    eprintln!("failed to read {}: {error}", source_path.display());
                    return ExitCode::from(1);
                }
            };
            let migrated = match migrate_repeated_let_source(&source) {
                Ok(migrated) => migrated,
                Err(error) => {
                    skipped += 1;
                    eprintln!(
                        "migration_skip: {}: {}",
                        source_path.display(),
                        error.message
                    );
                    continue;
                }
            };
            if migrated != source {
                if let Err(error) = fs::write(&source_path, migrated) {
                    eprintln!("failed to write {}: {error}", source_path.display());
                    return ExitCode::from(1);
                }
            }
        }
        if skipped > 0 {
            eprintln!("migration skipped {skipped} non-parseable source file(s)");
        }
        return ExitCode::SUCCESS;
    }

    let source = match crate::support::read_file(&path.to_string_lossy()) {
        Ok(source) => source,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    match migrate_repeated_let_source(&source) {
        Ok(migrated) => {
            print!("{migrated}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("parse_error: {}", error.message);
            ExitCode::from(1)
        }
    }
}

/// Formats every Terlan source file under a directory in place.
fn format_directory(root: &Path) -> ExitCode {
    let result = collect_format_paths(root).and_then(|paths| {
        for path in paths {
            if let Some(formatted) = directory_change(&path)? {
                fs::write(&path, formatted)
                    .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
            }
        }
        Ok(())
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Generated sources are exempt only when discovered through a directory.
fn directory_change(path: &Path) -> Result<Option<String>, String> {
    let source = fs::read_to_string(path)
        .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    if is_generated_do_not_edit(&source) {
        return Ok(None);
    }
    let formatted = parse_source(&path.to_string_lossy(), &source)?;
    Ok((formatted != source).then_some(formatted))
}

/// Returns whether a generated artifact explicitly forbids direct edits.
fn is_generated_do_not_edit(source: &str) -> bool {
    let header = source.lines().take(24).collect::<Vec<_>>().join("\n");
    header.contains("@generated true") && header.contains("@do-not-edit true")
}

/// Collects `.terl` files under a directory in deterministic order.
fn collect_format_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    collect_format_paths_into(root, &mut paths)?;
    paths.sort();
    Ok(paths)
}

/// Recursively collects formatter inputs.
fn collect_format_paths_into(dir: &Path, paths: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|err| format!("failed to read directory {}: {err}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| {
            format!(
                "failed to read directory entry under {}: {err}",
                dir.display()
            )
        })?;
        let path = entry.path();
        if path.is_dir() {
            collect_format_paths_into(&path, paths)?;
        } else if is_format_source_path(&path) {
            paths.push(path);
        }
    }
    Ok(())
}

/// Returns whether a path is a formatter-owned Terlan file.
fn is_format_source_path(path: &Path) -> bool {
    crate::terlan_html::is_terlan_artifact_template_path(path)
        || matches!(
            path.extension().and_then(|extension| extension.to_str()),
            Some("terl" | "terls")
        )
}

/// Parses a source module or script by extension.
///
/// Inputs:
/// - `path`: command input path used to choose parser behavior.
/// - `source`: raw module text.
///
/// Output:
/// - Canonically formatted module text on success.
/// - `String` parse error message on malformed syntax.
///
/// Transformation:
/// - Parses each source once, validates the resulting tree through syntax
///   output, and formats that same tree.
fn parse_source(path: &str, source: &str) -> Result<String, String> {
    let render = |error| {
        crate::formal_pipeline::render_source_parse_error(
            path,
            &error,
            crate::DiagnosticFormat::default(),
        )
    };
    if crate::terlan_html::is_terlan_artifact_template_path(path) {
        crate::terlan_html::validate_artifact_template_structure(source, path).map_err(
            |diagnostics| {
                let messages = diagnostics
                    .into_iter()
                    .map(|diagnostic| diagnostic.message)
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("parse_error: {path}: {messages}")
            },
        )?;
        crate::terlan_html::format_template_interpolations(source).map_err(|error| {
            format!(
                "parse_error: {path}: line {}: {}",
                error.line, error.message
            )
        })
    } else if path.ends_with(".terls") {
        let formatted = format_script_source(source).map_err(|error| {
            render(crate::terlan_syntax::EbnfCompileError::Parse(
                error.message,
                error.span,
            ))
        })?;
        crate::terlan_syntax::parse_script_as_syntax_output(
            &formatted,
            &crate::formal_pipeline::script_module_name(Path::new(path)),
        )
        .map_err(render)?;
        Ok(formatted)
    } else {
        match format_validated_source_module(source) {
            Ok(formatted) => Ok(formatted),
            Err(crate::terlan_syntax::EbnfCompileError::Parse(message, _))
                if message == REPEATED_LET_BINDING_DIAGNOSTIC =>
            {
                format_source_module_migrating_repeated_lets(source).map_err(|error| {
                    render(crate::terlan_syntax::EbnfCompileError::Parse(
                        error.message,
                        error.span,
                    ))
                })
            }
            Err(error) => Err(render(error)),
        }
    }
}

#[cfg(test)]
#[path = "fmt_test.rs"]
#[cfg(test)]
mod fmt_test;
