use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::commands::artifacts::fingerprint;
use crate::commands::source_layout::{
    expected_module_name_for_source_path, validate_module_layout,
};
use crate::terlan_hir::{parse_interface_text, syntax_module_output_to_interface};
use crate::terlan_syntax::syntax_contract_identity_matches_current;
use crate::terlan_typeck::expand_syntax_raw_macros;
use crate::CliState;

use super::TERLAN_PROJECT_MANIFEST_FILE;

/// Source root consumed by the shared build path.
///
/// Inputs:
/// - Produced from plain directory roots or manifest-backed source roots.
///
/// Output:
/// - Build-local root path plus optional package-root enforcement.
///
/// Transformation:
/// - Lets plain directory builds keep source-root-relative module layout while
///   manifest builds require the first source path segment to match the package
///   root declared by `terlan.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SourceRootBuildUnit {
    pub(super) path: PathBuf,
    pub(super) package_path: Option<Vec<String>>,
}

/// Writes project-local interfaces needed by per-file build compilation.
///
/// This is intentionally narrower than `terlc check`: it parses and validates
/// module layout, then publishes one transactional interface-cache generation
/// so the following per-module build pass resolves imports without sidecars.
pub(crate) fn prepare_source_root_interfaces(root: &Path, state: &CliState) -> Result<(), String> {
    let files = crate::formal_pipeline::terlan_check_sources_in_dir(root)
        .map_err(|error| error.to_string())?;
    prepare_source_interfaces(root, state, files)
}

/// Writes interfaces only for an already-selected source closure.
///
/// Inputs:
/// - `root` defines module identities for every selected source path.
/// - `state` supplies the interface cache and incremental-write policy.
/// - `files` is a caller-computed closure in deterministic source order.
///
/// Output:
/// - Current cached interfaces and dependency manifests for selected modules,
///   or the first parse, layout, or filesystem diagnostic.
///
/// Transformation:
/// - Reuses current incremental interfaces and derives public contracts from
///   the selected `.terl` implementations. All output bytes are prepared before
///   publication, so a failed graph leaves the prior cache generation unchanged.
pub(crate) fn prepare_source_interfaces(
    root: &Path,
    state: &CliState,
    files: Vec<PathBuf>,
) -> Result<(), String> {
    prepare_frontier_sources(root, state, files, None)
}

/// The source store checks the compiler and policy revisions and verifies
/// serialized values. An unavailable store falls back to normal parsing.
pub(super) fn incremental_source_cache(
    state: &CliState,
) -> Option<terlan_source_cache::DiskSourceCache> {
    if !state.incremental {
        return None;
    }
    let fallback = state.out_dir.join(".terlan");
    crate::formal_pipeline::source_artifacts::open(state.cache_dir.as_deref().unwrap_or(&fallback))
}

pub(crate) fn prepare_frontier_sources(
    root: &Path,
    state: &CliState,
    files: Vec<PathBuf>,
    inputs: Option<&crate::formal_pipeline::FrontierInputs>,
) -> Result<(), String> {
    let cache_dir = state
        .cache_dir
        .as_deref()
        .ok_or_else(|| "internal build error: interface cache directory missing".to_string())?;
    fs::create_dir_all(cache_dir).map_err(|err| {
        format!(
            "cannot create cache directory {}: {err}",
            cache_dir.display()
        )
    })?;
    let reader = state
        .incremental
        .then(|| terlan_storage::interface_cache::CheckedReader::open(cache_dir))
        .flatten();
    let started = std::time::Instant::now();
    let count = files.len();
    let mut current = 0usize;
    let mut hits = 0usize;
    // Open the syntax cache lazily when a checked interface is missing.
    let cache = std::cell::OnceCell::new();
    let mut scan = None;
    let mut prepared_interfaces = BTreeMap::<String, String>::new();
    for file in files {
        let path_text = file.to_string_lossy().to_string();
        let owned;
        let source = match inputs.and_then(|inputs| inputs.source(&file)) {
            Some(text) => text,
            None => {
                owned = crate::support::read_file(&path_text)?;
                &owned
            }
        };
        if reader
            .as_ref()
            .is_some_and(|reader| cached_interface_is_current(root, &file, source, reader))
        {
            current += 1;
            continue;
        }
        // This prepass expands local raw macros only. Never cache provider
        // resolution, checked manifests, or a decision about source layout.
        let prepare = || {
            let syntax = crate::formal_pipeline::parse_source_as_syntax_output(&path_text, source)
                .map_err(|error| {
                    crate::formal_pipeline::render_source_parse_error(
                        &path_text,
                        &error,
                        state.diagnostic_format,
                    )
                })?;
            let (syntax, diagnostics) = expand_syntax_raw_macros(syntax);
            if let Some(diagnostic) = diagnostics.first() {
                return Err(format!(
                    "{}: macro expansion failed during build interface prepass: {}",
                    path_text, diagnostic.message
                ));
            }
            let text = syntax_module_output_to_interface(&syntax).to_terlan_interface_text();
            Ok((syntax.module_name, text))
        };
        let (module, interface_text) =
            if let Some(store) = cache.get_or_init(|| incremental_source_cache(state)) {
                let scan = scan.get_or_insert_with(|| store.scan());
                let mut key = b"build-interface-v1\0".to_vec();
                key.extend_from_slice(file.as_os_str().as_encoded_bytes());
                let (summary, status) = scan.get_or_try_insert(&key, source.as_bytes(), prepare)?;
                hits += usize::from(status == terlan_source_cache::CacheStatus::Hit);
                summary
            } else {
                prepare()?
            };
        validate_module_layout(root, &file, &module)?;
        prepared_interfaces.insert(module, interface_text);
    }
    if let Some(scan) = scan {
        scan.finish();
    }
    if state.timings {
        eprintln!("terlc timing: build.interface-prepass: root={} files={count} current={current} source_hits={hits} elapsed={}ms", root.display(), started.elapsed().as_millis());
    }
    let publications = prepared_interfaces
        .into_iter()
        .map(
            |(module, interface)| crate::commands::interface_cache::InterfacePublication {
                module,
                interface,
                manifest: None,
            },
        )
        .collect::<Vec<_>>();
    crate::commands::interface_cache::publish(cache_dir, &publications)
}

/// Determines whether an implementation's emitted interface can skip parsing.
///
/// Inputs:
/// - `root`: source root that defines path-derived module identity.
/// - `file`: implementation source considered by the interface prepass.
/// - `source`: current implementation source text.
/// - `reader`: read-only access to the current interface bundle.
///
/// Output:
/// - `true` only for a complete, current interface-cache entry.
///
/// Transformation:
/// - Derives module identity without parsing implementation syntax, validates
///   the source and syntax-contract identities from the dependency manifest,
///   parses the signature-only interface artifact, and verifies both its type
///   and documentation hashes. Checked executable implementation reuse applies
///   the stronger current-dependency validation separately.
pub(super) fn cached_interface_is_current(
    root: &Path,
    file: &Path,
    source: &str,
    reader: &terlan_storage::interface_cache::CheckedReader,
) -> bool {
    let Ok(module) = expected_module_name_for_source_path(root, file) else {
        return false;
    };
    let Some((stored, bytes)) = reader.read(&module) else {
        return false;
    };
    let Some(manifest) = crate::commands::interface_cache::decode_manifest(&module, stored) else {
        return false;
    };
    if manifest.module != module
        || manifest.source_hash != fingerprint(source.as_bytes())
        || !syntax_contract_identity_matches_current(&manifest.syntax_contract_identity)
            .unwrap_or(false)
    {
        return false;
    }
    let Some((interface_module, interface)) = std::str::from_utf8(&bytes)
        .ok()
        .and_then(parse_interface_text)
    else {
        return false;
    };
    interface_module == module
        && manifest.interface_hash
            == fingerprint(interface.to_terlan_interface_type_text().as_bytes())
        && manifest.interface_doc_hash
            == fingerprint(interface.to_terlan_interface_doc_text().as_bytes())
}

/// Reports an empty build source root with nested-project guidance.
///
/// Inputs:
/// - `root`: source root that produced no `.terl` files.
///
/// Output:
/// - User-facing diagnostic text on stderr.
///
/// Transformation:
/// - Looks for nested `terlan.toml` project roots below the empty source root
///   and, when present, adds a concrete command hint so parent scratch
///   directories do not look like broken module-layout roots.
pub(super) fn report_empty_source_root(root: &Path) {
    let nested_projects = nested_project_roots(root).unwrap_or_default();
    if nested_projects.is_empty() {
        eprintln!("terlc build found no .terl files in {}", root.display());
        return;
    }

    let projects = nested_projects
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    eprintln!(
        "terlc build found no .terl files in {}. Found nested Terlan project(s): {projects}. Run `terlc build <project>` or `cd <project> && terlc build`.",
        root.display()
    );
}

/// Finds nested Terlan project roots under a directory.
///
/// Inputs:
/// - `root`: directory to scan for child project manifests.
///
/// Output:
/// - Sorted nested directories containing `terlan.toml`.
/// - `Err(message)` when the filesystem cannot be read.
///
/// Transformation:
/// - Recursively walks deterministic directory entries, records child
///   directories containing the canonical manifest, and does not descend into
///   a recorded project root.
fn nested_project_roots(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut projects = Vec::new();
    collect_nested_project_roots(root, &mut projects)?;
    projects.sort();
    Ok(projects)
}

/// Recursively collects nested Terlan project roots.
///
/// Inputs:
/// - `dir`: directory currently being scanned.
/// - `projects`: mutable list of discovered nested project roots.
///
/// Output:
/// - `Ok(())` when scan completes.
/// - `Err(message)` when an entry or file type cannot be read.
///
/// Transformation:
/// - Reads one directory level, sorts child entries, records manifest-bearing
///   child directories, and only descends into non-project directories.
fn collect_nested_project_roots(dir: &Path, projects: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|err| format!("failed to read dir {}: {}", dir.display(), err))?;
    let mut children = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| format!("failed to read dir entry: {err}"))?;
        let file_type = entry.file_type().map_err(|err| {
            format!(
                "failed to read file type for {}: {err}",
                entry.path().display()
            )
        })?;
        children.push((entry.path(), file_type));
    }
    children.sort_by(|left, right| left.0.cmp(&right.0));

    for (path, file_type) in children {
        if !file_type.is_dir() {
            continue;
        }
        if path.join(TERLAN_PROJECT_MANIFEST_FILE).is_file() {
            projects.push(path);
            continue;
        }
        collect_nested_project_roots(&path, projects)?;
    }
    Ok(())
}
