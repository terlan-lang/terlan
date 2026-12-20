use std::collections::BTreeSet;
use std::fs;
#[cfg(test)]
use std::path::PathBuf;
use std::path::{Component, Path};
#[cfg(test)]
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::terlan_quality::QualityResult;
use crate::terlan_syntax::{parse_module_as_syntax_output, SyntaxDeclarationPayload};

/// Creates one process- and time-scoped fixture directory for quality tests.
#[cfg(test)]
pub(crate) fn make_quality_temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "terlan_quality_{label}_{}_{}",
        std::process::id(),
        unique
    ));
    fs::create_dir_all(&path).expect("create quality fixture directory");
    path
}

/// Parses a fixed-width TSV document with one exact header row.
pub(crate) fn parse_tsv_rows(
    text: &str,
    header: &str,
    path: &str,
) -> QualityResult<Vec<Vec<String>>> {
    let mut lines = text.lines();
    let Some(actual_header) = lines.next() else {
        return Err(format!("{path}: missing header"));
    };
    if actual_header != header {
        return Err(format!(
            "{path}: expected header `{header}`, found `{actual_header}`"
        ));
    }
    let expected_columns = header.split('\t').count();
    let mut rows = Vec::new();
    for (index, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let columns = line.split('\t').map(str::to_string).collect::<Vec<_>>();
        if columns.len() != expected_columns {
            return Err(format!(
                "{path}: row {} has {} columns, expected {expected_columns}",
                index + 2,
                columns.len()
            ));
        }
        rows.push(columns);
    }
    Ok(rows)
}

/// Index declarations with the compiler grammar. A signature may span lines
/// or bind type parameters, and comments cannot supply a missing contract.
#[derive(Default)]
pub(super) struct PublicFunctions {
    pub names: BTreeSet<String>,
    pub annotated: BTreeSet<String>,
    pub tests: BTreeSet<String>,
}

impl PublicFunctions {
    pub(super) fn parse(text: &str) -> QualityResult<Self> {
        let module = parse_module_as_syntax_output(text)
            .map_err(|error| format!("cannot parse test declarations: {error:?}"))?;
        let mut functions = Self::default();
        for declaration in module.declarations {
            let SyntaxDeclarationPayload::Function {
                name,
                is_public: true,
                params,
                generic_params,
                ..
            } = declaration.payload
            else {
                continue;
            };
            if declaration.annotations.iter().any(|a| a.path == ["test"]) {
                functions.annotated.insert(name.clone());
                if params.is_empty() && generic_params.is_empty() {
                    functions.tests.insert(name.clone());
                }
            }
            functions.names.insert(name);
        }
        Ok(functions)
    }
}

/// Returns the recipe body of one Make target.
pub(crate) fn make_target_body(make_graph: &str, target: &str) -> Option<String> {
    let target_prefix = format!("{target}:");
    let mut lines = make_graph.lines();
    for line in lines.by_ref() {
        if line.trim_end().starts_with(&target_prefix) {
            break;
        }
    }
    let body = lines
        .take_while(|line| {
            line.starts_with('\t') || line.trim().is_empty() || line.starts_with('#')
        })
        .collect::<Vec<_>>()
        .join("\n");
    (!body.is_empty()).then_some(body)
}

/// Returns the ordered prerequisite list declared by one Make target.
pub(crate) fn make_target_prerequisites(make_graph: &str, target: &str) -> Option<Vec<String>> {
    let target_prefix = format!("{target}:");
    let lines = make_graph.lines().collect::<Vec<_>>();
    let start = lines
        .iter()
        .position(|line| line.trim_end().starts_with(&target_prefix))?;
    let mut header = lines[start]
        .trim_end()
        .strip_prefix(&target_prefix)?
        .trim()
        .to_string();
    let mut index = start;
    while header.ends_with('\\') {
        header.pop();
        index += 1;
        let continuation = lines.get(index)?.trim();
        header.push(' ');
        header.push_str(continuation);
    }
    Some(
        header
            .split_whitespace()
            .filter(|token| *token != "\\")
            .map(str::to_owned)
            .collect(),
    )
}

/// Reads the root Makefile and every literal included Make source in parse order.
pub(crate) fn read_make_graph(root: &Path) -> QualityResult<String> {
    let mut graph = String::new();
    let mut visited = BTreeSet::new();
    append_make_source(root, "Makefile", false, &mut visited, &mut graph)?;
    Ok(graph)
}

fn append_make_source(
    root: &Path,
    relative: &str,
    optional: bool,
    visited: &mut BTreeSet<String>,
    graph: &mut String,
) -> QualityResult<()> {
    let path = Path::new(relative);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!(
            "{relative}: literal Make include must stay inside the repository"
        ));
    }
    if !visited.insert(relative.to_string()) {
        return Ok(());
    }
    let text = match fs::read_to_string(root.join(path)) {
        Ok(text) => text,
        Err(error) if optional && error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("{relative}: failed to read Make source: {error}")),
    };
    graph.push_str(&text);
    graph.push('\n');
    for (include, optional) in literal_make_includes(&text) {
        append_make_source(root, &include, optional, visited, graph)?;
    }
    Ok(())
}

fn literal_make_includes(text: &str) -> Vec<(String, bool)> {
    text.lines()
        .filter(|line| !line.starts_with('\t'))
        .filter_map(|line| {
            let line = line.trim_start();
            line.strip_prefix("include ")
                .map(|paths| (paths, false))
                .or_else(|| line.strip_prefix("-include ").map(|paths| (paths, true)))
        })
        .flat_map(|(paths, optional)| {
            paths
                .split_whitespace()
                .filter(|path| !path.contains(['$', '%']))
                .map(move |path| (path.to_string(), optional))
        })
        .collect()
}

/// Writes one canonical, newline-terminated JSON quality report.
pub(crate) fn write_json_report<T: Serialize>(path: &Path, report: &T) -> QualityResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "{}: failed to create report directory: {error}",
                parent.display()
            )
        })?;
    }
    let text = serde_json::to_string_pretty(report)
        .map_err(|error| format!("{}: failed to serialize report: {error}", path.display()))?;
    fs::write(path, format!("{text}\n"))
        .map_err(|error| format!("{}: failed to write report: {error}", path.display()))
}

/// Validates textual anchors across a Rust module and its path-split children.
pub(crate) fn validate_required_terms(
    root: &Path,
    relative: &str,
    terms: &[&str],
    label: &str,
) -> QualityResult<Vec<String>> {
    let path = root.join(relative);
    let mut text = fs::read_to_string(&path)
        .map_err(|error| format!("{relative}: failed to read {label}: {error}"))?;
    if path.extension().and_then(|extension| extension.to_str()) == Some("rs") {
        if let (Some(parent), Some(stem)) = (path.parent(), path.file_stem()) {
            let module_directory = parent.join(stem);
            if module_directory.is_dir() {
                append_rust_tree(&module_directory, &mut text)?;
            }
        }
    }
    Ok(terms
        .iter()
        .filter(|term| !text.contains(**term))
        .map(|term| format!("{relative}: missing {label} anchor `{term}`"))
        .collect())
}

fn append_rust_tree(directory: &Path, output: &mut String) -> QualityResult<()> {
    let mut entries = fs::read_dir(directory)
        .map_err(|error| {
            format!(
                "{}: failed to read module directory: {error}",
                directory.display()
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            format!(
                "{}: failed to inspect module directory: {error}",
                directory.display()
            )
        })?;
    entries.sort_by_key(std::fs::DirEntry::path);
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            append_rust_tree(&path, output)?;
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("rs") {
            output.push('\n');
            output.push_str(&fs::read_to_string(&path).map_err(|error| {
                format!("{}: failed to read module source: {error}", path.display())
            })?);
        }
    }
    Ok(())
}

/// Parse the module using the same grammar as the compiler.
pub(super) fn parse_terlan_contract(
    root: &Path,
    relative: &str,
    label: &str,
) -> QualityResult<crate::terlan_syntax::SyntaxModuleOutput> {
    let source = fs::read_to_string(root.join(relative))
        .map_err(|error| format!("{relative}: failed to read {label}: {error}"))?;
    parse_module_as_syntax_output(&source)
        .map_err(|error| format!("{relative}: failed to parse {label}: {error:?}"))
}

/// Compare type spellings independently of layout.
pub(super) fn normalized_type(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

/// Collect public test declarations from parsed source, including multiline signatures.
pub(crate) fn annotated_public_test_names(
    root: &Path,
    relative: &str,
    diagnostics: &mut Vec<String>,
) -> BTreeSet<String> {
    let module = match parse_terlan_contract(root, relative, "positive test file") {
        Ok(module) => module,
        Err(error) => {
            diagnostics.push(error);
            return BTreeSet::new();
        }
    };
    module
        .declarations
        .into_iter()
        .filter_map(|declaration| match declaration.payload {
            SyntaxDeclarationPayload::Function {
                name,
                is_public: true,
                params,
                ..
            } if params.is_empty()
                && declaration.annotations.iter().any(|a| a.path == ["test"]) =>
            {
                Some(name)
            }
            _ => None,
        })
        .collect()
}
