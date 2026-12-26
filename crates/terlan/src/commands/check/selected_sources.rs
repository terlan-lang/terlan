//! Source interfaces reachable from explicitly selected check inputs.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::commands::source_closure::{SourceModule, SourceModuleIndex};
use terlan_source_cache::{CacheStatus, DiskSourceCache};

use crate::commands::source_layout::{
    expected_module_name_for_source_path, validate_module_layout,
};
use crate::formal_pipeline::{source_dependency_modules, terlan_check_sources_in_dir};
use crate::terlan_syntax::SyntaxModuleOutput;
use crate::CliState;

pub(super) type SourceInput = (PathBuf, String, SyntaxModuleOutput);

#[derive(Default)]
struct Reuse {
    disk_hits: usize,
    disk_misses: usize,
}

/// Indexes paths first, then parses only selected files and their import closure.
pub(super) fn collect(
    roots: &[PathBuf],
    selected: &HashSet<PathBuf>,
    state: &CliState,
    file_manifest: Option<&Path>,
) -> Result<Vec<SourceInput>, String> {
    let started = Instant::now();
    let cache = state
        .cache_dir
        .as_deref()
        .and_then(crate::formal_pipeline::source_artifacts::open);
    let mut reuse = Reuse::default();
    let roots = roots
        .iter()
        .map(|root| {
            root.canonicalize().map_err(|error| {
                format!(
                    "cannot resolve check source root {}: {error}",
                    root.display()
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut modules = Vec::new();
    let mut seen = BTreeSet::new();
    for root in &roots {
        for path in terlan_check_sources_in_dir(root).map_err(|error| error.to_string())? {
            let identity = expected_module_name_for_source_path(root, &path)?;
            let path = path.canonicalize().map_err(|error| error.to_string())?;
            if seen.insert((identity.clone(), path.clone())) {
                modules.push(SourceModule {
                    identity,
                    root: root.clone(),
                    path,
                });
            }
        }
    }
    let index = SourceModuleIndex::new(modules).map_err(|error| error.to_string())?;
    let mut inputs = BTreeMap::new();
    let mut initial = Vec::new();
    let mut selected = selected.iter().collect::<Vec<_>>();
    selected.sort();
    for path in selected {
        let input = read(path, state, cache.as_ref(), &mut reuse, file_manifest)?;
        if let Some(root) = roots.iter().find(|root| path.starts_with(root)) {
            validate_module_layout(root, path, &input.2.module_name)?;
        }
        initial.extend(source_dependency_modules(&input.2));
        inputs.insert(path.clone(), input);
    }
    index.transitive_closure(initial, &mut |module| {
        if !inputs.contains_key(&module.path) {
            let input = read(
                &module.path,
                state,
                cache.as_ref(),
                &mut reuse,
                file_manifest,
            )?;
            validate_module_layout(&module.root, &module.path, &input.2.module_name)?;
            inputs.insert(module.path.clone(), input);
        }
        Ok::<_, String>(
            source_dependency_modules(&inputs[&module.path].2)
                .into_iter()
                .collect(),
        )
    })?;
    if state.timings {
        eprintln!(
            "terlc timing: check.source-closure: discovered={} reachable={} disk_hits={} disk_misses={} elapsed={}ms {}",
            index.len(), inputs.len(), reuse.disk_hits, reuse.disk_misses,
            started.elapsed().as_millis(), crate::compiler_timings::memory_fields(),
        );
    }
    Ok(inputs.into_values().collect())
}

fn read(
    path: &Path,
    state: &CliState,
    cache: Option<&DiskSourceCache>,
    reuse: &mut Reuse,
    file_manifest: Option<&Path>,
) -> Result<SourceInput, String> {
    let display = path.to_string_lossy();
    let source = super::command::read_check_source(&display, file_manifest)?;
    let parsed =
        crate::formal_pipeline::source_artifacts::parse_with_status(cache, &display, &source);
    let (syntax, status) = parsed.map_err(|error| {
        if let Some(manifest) = file_manifest {
            super::command::report_parse_error(manifest, &display, &source, &error);
        }
        crate::formal_pipeline::render_source_parse_error(&display, &error, state.diagnostic_format)
    })?;
    match status {
        CacheStatus::Hit => reuse.disk_hits += 1,
        CacheStatus::Miss => reuse.disk_misses += 1,
    }
    Ok((path.to_path_buf(), source, syntax))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_transitive_dependencies_without_parsing_unreachable_sources() {
        let fixture = tempfile::tempdir().expect("fixture");
        let own = fixture.path().join("src");
        let dependency = fixture.path().join("dependency");
        std::fs::create_dir_all(own.join("app")).unwrap();
        std::fs::create_dir_all(dependency.join("dep")).unwrap();
        let selected = own.join("app/Selected.terl");
        let provider = dependency.join("dep/Provider.terl");
        let transitive = dependency.join("dep/Transitive.terl");
        std::fs::write(
            &selected,
            "module app.Selected.\nimport dep.Provider.\npub value(): Int -> Provider.value().\n",
        )
        .unwrap();
        std::fs::write(&provider, "module dep.Provider.\nimport dep.Transitive.\npub value(): Int -> Transitive.value().\n").unwrap();
        std::fs::write(
            &transitive,
            "module dep.Transitive.\npub value(): Int -> 7.\n",
        )
        .unwrap();
        for path in [
            own.join("app/Unused.terl"),
            dependency.join("dep/Unused.terl"),
        ] {
            std::fs::write(path, "not valid Terlan").unwrap();
        }
        let roots = vec![own, dependency];
        let selected_paths = HashSet::from([selected.canonicalize().unwrap()]);
        let state = CliState {
            cache_dir: Some(fixture.path().join("cache")),
            ..CliState::default()
        };
        let inputs = collect(&roots, &selected_paths, &state, None).unwrap();
        let modules = inputs
            .iter()
            .map(|(_, _, syntax)| syntax.module_name.as_str())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            modules,
            BTreeSet::from(["app.Selected", "dep.Provider", "dep.Transitive"])
        );

        std::fs::write(&transitive, "not valid Terlan").unwrap();
        let error = collect(&roots, &selected_paths, &state, None).unwrap_err();
        assert!(error.contains("Transitive.terl"), "{error}");
    }

    #[test]
    fn persistent_syntax_hits_preserve_values_and_reject_edited_source() {
        let fixture = tempfile::tempdir().unwrap();
        let source = fixture.path().join("Value.terl");
        std::fs::write(&source, "module app.Value.\npub value(): Int -> 7.\n").unwrap();
        let path = fixture.path().join("cache.sqlite3");
        let state = CliState::default();
        let cache = DiskSourceCache::open(&path, b"test-frontend", 8, 1024 * 1024).unwrap();
        let mut reuse = Reuse::default();
        let first = read(&source, &state, Some(&cache), &mut reuse, None).unwrap();
        assert_eq!((reuse.disk_hits, reuse.disk_misses), (0, 1));
        drop(cache);
        let cache = DiskSourceCache::open(&path, b"test-frontend", 8, 1024 * 1024).unwrap();
        let second = read(&source, &state, Some(&cache), &mut reuse, None).unwrap();
        assert_eq!(first, second);
        assert_eq!((reuse.disk_hits, reuse.disk_misses), (1, 1));
        std::fs::write(&source, "module app.Value.\npub broken(: Int -> 7.\n").unwrap();
        assert!(read(&source, &state, Some(&cache), &mut reuse, None).is_err());
    }
}
