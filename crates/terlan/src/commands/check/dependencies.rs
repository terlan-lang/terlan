//! Source interfaces for the selected package's declared dependency graph.

use crate::formal_pipeline::interface_graph::evidence::SourceDigest;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::formal_pipeline::source_artifacts::{self, Access};
use std::time::{Duration, Instant};
use terlan_source_cache::{CacheStatus, DiskSourceCache};

use crate::commands::build::{project_check_source_roots, project_manifest};
use crate::commands::source_layout::validate_module_layout;
use crate::formal_pipeline::terlan_check_sources_in_dir;
use crate::terlan_syntax::SyntaxModuleOutput;

/// Resolve external package roots when the caller has not already done so.
fn dependency_roots(checked_root: &Path) -> Result<Vec<PathBuf>, String> {
    let checked_root = checked_root.canonicalize().map_err(|error| {
        format!(
            "cannot resolve check source root {}: {error}",
            checked_root.display()
        )
    })?;
    let Some(project_dir) = crate::commands::source_libraries::nearest_package_root(&checked_root)
    else {
        return Ok(Vec::new());
    };
    let manifest = project_manifest::read_project_manifest(&project_dir.join("terlan.toml"))?;
    if manifest.dependencies.is_empty() {
        return Ok(Vec::new());
    }
    let own_roots = manifest
        .source_roots
        .iter()
        .map(|root| project_dir.join(root).canonicalize())
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|error| format!("cannot resolve package source roots: {error}"))?;
    let roots = project_check_source_roots(project_dir, &manifest)?;
    Ok(roots
        .into_iter()
        .filter(|root| !own_roots.contains(root))
        .collect())
}

#[derive(Default)]
struct Reuse {
    hits: usize,
    misses: usize,
    digest: SourceDigest,
}

impl Reuse {
    fn report(&self, started: Instant, complete: bool) {
        eprintln!(
            "terlc timing: check.dependencies: loaded={} disk_hits={} disk_misses={} complete={complete} elapsed={}ms {}",
            self.hits + self.misses, self.hits, self.misses,
            started.elapsed().as_millis(), crate::compiler_timings::memory_fields(),
        );
    }
}

/// Read every dependency, including providers of implicit trait implementations.
/// Only syntax is reusable. Root membership and layout are checked on every pass.
pub(super) fn source_interfaces(
    checked_root: &Path,
    resolved_roots: Option<&[PathBuf]>,
    cache: Option<&DiskSourceCache>,
    state: &crate::CliState,
) -> Result<Vec<(PathBuf, SyntaxModuleOutput)>, String> {
    inventory(checked_root, resolved_roots, cache, state).map(|inventory| inventory.sources)
}

/// Check reachable dependency headers before accepting a cached client. An
/// invalid provider and its corrected form can render the same interface.
pub(super) fn valid_dependencies<'a>(
    roots: impl Iterator<Item = &'a SyntaxModuleOutput>,
    sources: &[(PathBuf, SyntaxModuleOutput)],
    state: &crate::CliState,
) -> bool {
    if sources.is_empty() {
        return true;
    }
    let by_name = sources
        .iter()
        .map(|(_, module)| (module.module_name.as_str(), module))
        .collect::<std::collections::HashMap<_, _>>();
    let roots = roots.collect::<Vec<_>>();
    let mut pending = roots
        .iter()
        .copied()
        .flat_map(crate::terlan_syntax::syntax_dependency_modules)
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    while let Some(name) = pending.pop() {
        if let Some(module) = by_name.get(name.as_str()) {
            if seen.insert(name) {
                pending.extend(crate::terlan_syntax::syntax_dependency_modules(module));
            }
        }
    }
    valid_provider_headers(
        roots.into_iter(),
        sources
            .iter()
            .filter(|(_, module)| seen.contains(&module.module_name))
            .map(|(path, syntax)| (path.as_path(), syntax)),
        state,
    )
}

/// Selected checks already have the source closure. Reuse it instead of
/// scanning the workspace again or checking unrelated module bodies.
pub(super) fn valid_provider_headers<'a>(
    roots: impl Iterator<Item = &'a SyntaxModuleOutput>,
    sources: impl Iterator<Item = (&'a Path, &'a SyntaxModuleOutput)>,
    state: &crate::CliState,
) -> bool {
    let reachable = sources.collect::<Vec<_>>();
    let available = roots
        .chain(reachable.iter().map(|(_, module)| *module))
        .map(|module| module.module_name.as_str())
        .collect::<HashSet<_>>();
    for &(path, module) in &reachable {
        if !valid_imports(path, module, &available, state) {
            return false;
        }
    }
    let errors = crate::terlan_hir::dependency_receiver_diagnostics(
        reachable.iter().map(|(_, syntax)| *syntax),
    );
    for (index, diagnostic) in &errors {
        let (path, module) = reachable[*index];
        crate::support::emit_diagnostic(
            "type_error",
            &format!(
                "dependency `{}`: {}",
                module.module_name, diagnostic.message
            ),
            &path.to_string_lossy(),
            diagnostic.span.start,
            diagnostic.span.end,
            state.diagnostic_format,
        );
    }
    errors.is_empty()
}

/// Validate explicit package imports against this invocation's source closure.
/// Candidate sets for remote calls also contain aliases and type names, so
/// treating every candidate as a required module would reject valid sources.
fn valid_imports(
    path: &Path,
    module: &SyntaxModuleOutput,
    available: &HashSet<&str>,
    state: &crate::CliState,
) -> bool {
    use crate::terlan_syntax::{SyntaxDeclarationPayload, SyntaxImportKind};
    let provided = |name: &str| {
        available.contains(name) || crate::support::js_binding_registry::source_path(name).is_some()
    };
    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Import {
            import_kind: SyntaxImportKind::Module,
            module_name,
            items,
            is_selected,
            ..
        } = &declaration.payload
        else {
            continue;
        };
        // Std interfaces are loaded separately from the package graph.
        if module_name == "std" || module_name.starts_with("std.") || provided(module_name) {
            continue;
        }
        // A selected import can group several modules from one namespace.
        let missing = items
            .iter()
            .map(|item| format!("{module_name}.{}", item.name))
            .find(|candidate| !provided(candidate));
        let Some(name) = missing else { continue };
        let provider =
            crate::terlan_syntax::syntax_module_import_identity(module_name, items, *is_selected);
        let identity = if provider == *module_name
            && module_name
                .rsplit('.')
                .next()
                .is_some_and(|part| part.starts_with(char::is_lowercase))
        {
            name
        } else {
            provider
        };
        crate::support::emit_diagnostic(
            "type_error",
            &format!(
                "cannot resolve module `{identity}` imported by `{}`",
                module.module_name
            ),
            &path.to_string_lossy(),
            declaration.span.start,
            declaration.span.end,
            state.diagnostic_format,
        );
        return false;
    }
    true
}

pub(super) struct Inventory {
    pub sources: Vec<(PathBuf, SyntaxModuleOutput)>,
    pub identity: [u8; 32],
}

pub(super) fn inventory(
    checked_root: &Path,
    resolved_roots: Option<&[PathBuf]>,
    cache: Option<&DiskSourceCache>,
    state: &crate::CliState,
) -> Result<Inventory, String> {
    let owned;
    let roots = match resolved_roots {
        Some(roots) => roots,
        None => {
            owned = dependency_roots(checked_root)?;
            &owned
        }
    };
    let started = Instant::now();
    let mut last_report = started;
    let mut scan = cache.map(DiskSourceCache::scan);
    let mut reuse = Reuse::default();
    let mut sources = Vec::new();
    for root in roots {
        for path in terlan_check_sources_in_dir(root).map_err(|error| error.to_string())? {
            let syntax = read_dependency(
                root,
                &path,
                scan.as_mut().map(Access::Scanning),
                &mut reuse,
                state.diagnostic_format,
            )?;
            sources.push((path, syntax));
            if state.timings && last_report.elapsed() >= Duration::from_secs(10) {
                reuse.report(started, false);
                last_report = Instant::now();
            }
        }
    }
    if let Some(scan) = scan {
        scan.finish();
    }
    if state.timings {
        reuse.report(started, true);
    }
    Ok(Inventory {
        sources,
        identity: reuse.digest.finish(),
    })
}

fn read_dependency(
    root: &Path,
    path: &Path,
    cache: Option<Access<'_, '_>>,
    reuse: &mut Reuse,
    format: crate::DiagnosticFormat,
) -> Result<SyntaxModuleOutput, String> {
    let display = path.to_string_lossy();
    let text = crate::support::read_file(&display)?;
    reuse.digest.record(path, &text);
    let (syntax, status) =
        source_artifacts::parse_cached(cache, &display, &text).map_err(|error| {
            crate::formal_pipeline::render_source_parse_error(&display, &error, format)
        })?;
    match status {
        CacheStatus::Hit => reuse.hits += 1,
        CacheStatus::Miss => reuse.misses += 1,
    }
    validate_module_layout(root, path, &syntax.module_name)?;
    Ok(syntax)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_reuses_only_current_syntax_and_revalidates_layout() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("src");
        let dep = root.join("dep");
        std::fs::create_dir_all(&dep).unwrap();
        let file = dep.join("Provider.terl");
        let text = "module dep.Provider.\npub value(): Int -> 1.\n";
        std::fs::write(&file, text).unwrap();
        let cache = crate::formal_pipeline::source_artifacts::open(fixture.path()).unwrap();
        let immediate = || Some(Access::Immediate(&cache));
        let mut reuse = Reuse::default();
        read_dependency(&root, &file, immediate(), &mut reuse, Default::default()).unwrap();
        read_dependency(&root, &file, immediate(), &mut reuse, Default::default()).unwrap();
        assert_eq!((reuse.hits, reuse.misses), (1, 1));
        assert!(read_dependency(&dep, &file, immediate(), &mut reuse, Default::default()).is_err());
        std::fs::write(&file, text.replace("1.", "2.")).unwrap();
        let edited =
            read_dependency(&root, &file, immediate(), &mut reuse, Default::default()).unwrap();
        assert_eq!((reuse.hits, reuse.misses), (2, 2));
        let direct = read_dependency(&root, &file, None, &mut reuse, Default::default()).unwrap();
        assert_eq!(
            serde_json::to_value(edited).unwrap(),
            serde_json::to_value(direct).unwrap()
        );
        std::fs::write(&file, "module dep.Provider. pub broken(").unwrap();
        assert!(
            read_dependency(&root, &file, immediate(), &mut reuse, Default::default()).is_err()
        );
        std::fs::remove_file(&file).unwrap();
        assert!(
            read_dependency(&root, &file, immediate(), &mut reuse, Default::default()).is_err()
        );
    }

    #[test]
    fn warm_directory_still_discovers_new_unreferenced_providers() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("src");
        let dep = root.join("dep");
        std::fs::create_dir_all(&dep).unwrap();
        let roots = std::slice::from_ref(&root);
        let cache = crate::formal_pipeline::source_artifacts::open(fixture.path()).unwrap();
        let read = || {
            source_interfaces(
                &root,
                Some(roots),
                Some(&cache),
                &crate::CliState::default(),
            )
        };
        std::fs::write(dep.join("Provider.terl"), "module dep.Provider.").unwrap();
        assert_eq!(read().unwrap().len(), 1);
        let second = dep.join("Other.terl");
        std::fs::write(&second, "module dep.Wrong.").unwrap();
        assert!(read().is_err());
        std::fs::write(&second, "module dep.Other.").unwrap();
        assert_eq!(read().unwrap().len(), 2);
        std::fs::remove_file(second).unwrap();
        assert_eq!(read().unwrap().len(), 1);
    }
}
