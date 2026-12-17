use super::{syntax_module_dependencies, SourceModule, SourceModuleIndex, TestProjectContext};
use crate::formal_pipeline::FrontierInputs;
use crate::CliState;
use std::path::PathBuf;
use terlan_source_cache::CacheStatus;

/// Focused tests only publish the reachable subset of this inventory.
/// Keep that mutable subset separate from standalone bundles, directory
/// builds and other projects using the same explicit cache. The project
/// root is canonical and the ordered compilation roots define its scope.
pub(in crate::commands::test) fn focused_cache_dir(context: &TestProjectContext) -> PathBuf {
    use sha2::{Digest, Sha256};

    let mut digest = Sha256::new();
    for root in std::iter::once(&context.project_root).chain(&context.compilation_source_roots) {
        let bytes = root.as_os_str().as_encoded_bytes();
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    let key: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    context.cache_dir.join("focused-v1").join(key)
}

/// Only persist syntactic edges. Resolve them again in the current index,
/// including names that had no provider in the previous build.
pub(super) fn reachable(
    sources: &SourceModuleIndex,
    roots: Vec<String>,
    state: &CliState,
) -> Result<(Vec<SourceModule>, FrontierInputs), String> {
    let started = std::time::Instant::now();
    let cache = state
        .cache_dir
        .as_deref()
        .filter(|_| state.incremental)
        .and_then(crate::formal_pipeline::source_artifacts::open);
    let mut scan = cache.as_ref().map(|cache| cache.scan());
    let mut inputs = FrontierInputs::default();
    let mut hits = 0;
    let selected = sources.transitive_closure(roots, &mut |module| {
        let path = module.path.to_string_lossy();
        let source = crate::support::read_file(&path)?;
        let parse = || {
            crate::formal_pipeline::parse_source_as_syntax_output(&path, &source)
                .map(|syntax| syntax_module_dependencies(&syntax))
                .map_err(|error| {
                    crate::formal_pipeline::render_source_parse_error(
                        &path,
                        &error,
                        state.diagnostic_format,
                    )
                })
        };
        let imports = if let Some(scan) = &mut scan {
            let mut key = b"focused-imports-v1\0".to_vec();
            key.extend_from_slice(module.path.as_os_str().as_encoded_bytes());
            let (imports, status) = scan.get_or_try_insert(&key, source.as_bytes(), parse)?;
            hits += usize::from(status == CacheStatus::Hit);
            imports
        } else {
            parse()?
        };
        inputs.capture(&module.path, source);
        Ok(imports)
    })?;
    if let Some(scan) = scan {
        scan.finish();
    }
    if state.timings {
        eprintln!(
            "terlc timing: test.import-closure: modules={} hits={hits} elapsed={}ms",
            selected.len(),
            started.elapsed().as_millis()
        );
    }
    Ok((selected, inputs))
}

#[cfg(test)]
mod focused_inventory_tests {
    use super::super::prepare_project_source_interface_closure;
    use super::*;
    use crate::CliState;

    #[test]
    fn removed_test_leaves_live_unimported_sibling_and_other_projects_intact() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("first");
        std::fs::create_dir_all(root.join("probe")).unwrap();
        let mut context = TestProjectContext {
            project_root: root.clone(),
            compilation_source_roots: vec![root.clone()],
            coverage_source_roots: vec![root.clone()],
            cache_dir: dir.path().join("shared"),
            native_helper_environment: vec![],
            native_helper_candidates: vec![],
        };
        let first = focused_cache_dir(&context);
        context.project_root = dir.path().join("second");
        let second = focused_cache_dir(&context);
        assert_ne!(first, second);
        context.project_root = root.clone();
        context.cache_dir = first.clone();
        let state = CliState {
            cache_dir: Some(first.clone()),
            incremental: true,
            ..CliState::default()
        };
        for module in ["OldTest", "SiblingTest"] {
            let file = root.join("probe").join(format!("{module}.terl"));
            std::fs::write(
                &file,
                format!("module probe.{module}. pub works(): Bool -> true."),
            )
            .unwrap();
            for cache in [&first, &second] {
                crate::commands::interface_cache::publish_checked_source(
                    cache,
                    &file,
                    &crate::commands::interface_cache::InterfacePublication {
                        module: format!("probe.{module}"),
                        interface: format!("module probe.{module}. pub works(): Bool."),
                        manifest: None,
                    },
                )
                .unwrap();
            }
        }
        std::fs::remove_file(root.join("probe/OldTest.terl")).unwrap();
        let current = root.join("probe/NewTest.terl");
        let source = "module probe.NewTest. pub works(): Bool -> true.";
        std::fs::write(&current, source).unwrap();
        prepare_project_source_interface_closure(
            &context,
            &state,
            current.to_str().unwrap(),
            source,
        )
        .unwrap();
        use crate::commands::interface_cache::read_interface;
        assert!(read_interface(&first, "probe.OldTest").is_none());
        assert!(read_interface(&first, "probe.SiblingTest").is_some());
        assert!(read_interface(&second, "probe.OldTest").is_some());
    }
}

#[cfg(test)]
mod import_tests {
    use super::*;

    #[test]
    fn warm_imports_rediscover_missing_providers_and_follow_edits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let state = CliState {
            cache_dir: Some(root.join("cache")),
            incremental: true,
            ..CliState::default()
        };
        let module = |name: &str| SourceModule {
            identity: format!("app.{name}"),
            root: root.to_owned(),
            path: root.join(format!("{name}.terl")),
        };
        let walk = |names: &[&str]| {
            let index =
                SourceModuleIndex::new(names.iter().map(|name| module(name)).collect()).unwrap();
            reachable(&index, vec!["app.Entry".to_owned()], &state)
                .map(|(found, _)| found.into_iter().map(|m| m.identity).collect::<Vec<_>>())
        };
        let entry = module("Entry").path;
        let first = "module app.Entry. import app.Left. pub read(): Int -> Left.read().";
        std::fs::write(&entry, first).unwrap();
        assert_eq!(walk(&["Entry"]).unwrap(), ["app.Entry"]);
        for name in ["Left", "Next"] {
            std::fs::write(
                module(name).path,
                format!("module app.{name}. pub read(): Int -> 7."),
            )
            .unwrap();
        }
        let all = &["Entry", "Left", "Next"];
        assert_eq!(walk(all).unwrap(), ["app.Entry", "app.Left"]);
        assert_eq!(walk(&["Entry", "Next"]).unwrap(), ["app.Entry"]);
        std::fs::write(&entry, first.replace("Left", "Next")).unwrap();
        assert_eq!(walk(all).unwrap(), ["app.Entry", "app.Next"]);
        std::fs::write(entry, "module app.Entry. pub broken(").unwrap();
        assert!(walk(all).is_err());
    }
}
