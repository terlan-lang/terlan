//! Reachable project-source compilation for focused VM tests.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use crate::commands::build::vm_artifact::parallel_compile::{
    bounded_worker_limit, run_indexed_with_worker_states, ParallelTaskError,
};
use crate::terlan_typeck::{CoreImportKind, CoreModule};
use crate::CliState;
use terlan_native_planning::{SourceModule, SourceModuleIndex};

use super::execution::{TestCompiledModule, TestProjectContext};
use super::project_context::test_target_profile_options;

mod focused_cache;
pub(super) use focused_cache::focused_cache_dir;

/// Prepares interfaces for project modules referenced by one focused test.
///
/// Inputs:
/// - The project source roots and cache from `context`.
/// - The active compiler `state` and focused test source.
///
/// Output:
/// - Whether the entry source still has a matching checked manifest, or
///   the first source-layout, duplicate-module, parse, or interface error.
///
/// Transformation:
/// - Indexes module paths without parsing unused sources, expands grouped
///   imports into possible sibling providers, follows imports and qualified references breadth-first, and prepares files grouped by
///   their original source-root order.
pub(super) fn prepare_project_source_interface_closure(
    context: &TestProjectContext,
    state: &CliState,
    test_path: &str,
    test_source: &str,
) -> Result<bool, String> {
    prepare_test_interface_closure(context, state, [(test_path, test_source)])
}

/// Resolve one union of the selected modules' dependencies, whether the
/// selector was a single file, a directory or a group of explicit paths.
pub(super) fn prepare_test_interface_closure<'a>(
    context: &TestProjectContext,
    state: &CliState,
    tests: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<bool, String> {
    let started = Instant::now();
    let mut dependencies = BTreeSet::new();
    let mut entries = Vec::new();
    for (path, source) in tests {
        let syntax = crate::formal_pipeline::parse_source_as_syntax_output(path, source).map_err(
            |error| {
                crate::formal_pipeline::render_source_parse_error(
                    path,
                    &error,
                    state.diagnostic_format,
                )
            },
        )?;
        dependencies.extend(syntax_module_dependencies(&syntax));
        entries.push((syntax.module_name, source));
    }
    let mut sources = Vec::new();
    let mut seen_sources = BTreeSet::new();
    let mut discovered = 0_usize;
    for root in &context.compilation_source_roots {
        let files = crate::formal_pipeline::terlan_check_sources_in_dir(root)
            .map_err(|error| error.to_string())?;
        discovered += files.len();
        for file in files {
            let identity =
                crate::commands::source_layout::expected_module_name_for_source_path(root, &file)?;
            let canonical = file.canonicalize().map_err(|error| {
                format!("cannot resolve project source {}: {error}", file.display())
            })?;
            if !seen_sources.insert((identity.clone(), canonical)) {
                continue;
            }
            sources.push(SourceModule {
                identity,
                root: root.clone(),
                path: file,
            });
        }
    }

    let sources = SourceModuleIndex::new(sources).map_err(|error| error.to_string())?;
    let (selected_sources, inputs) =
        focused_cache::reachable(&sources, dependencies.into_iter().collect(), state)?;
    // Reconcile only after successful discovery and closure validation.
    // A live sibling need not be imported by this test.
    let inventory = seen_sources.into_iter().map(|(name, _)| name).collect();
    terlan_storage::interface_cache::retain_inventory(&context.cache_dir, &inventory)?;
    let mut selected = BTreeMap::<PathBuf, Vec<PathBuf>>::new();
    for module in selected_sources {
        selected.entry(module.root).or_default().push(module.path);
    }
    let selected_count = selected.values().map(Vec::len).sum::<usize>();
    for root in &context.compilation_source_roots {
        let Some(files) = selected.remove(root) else {
            continue;
        };
        crate::commands::build::prepare_frontier_sources(root, state, files, Some(&inputs))?;
    }
    if state.timings {
        eprintln!(
            "terlc timing: test.interface-closure: discovered={discovered} reachable={selected_count} elapsed={}ms {}",
            started.elapsed().as_millis(),
            crate::compiler_timings::memory_fields()
        );
    }
    inputs.validate().map_err(|error| error.to_string())?;
    Ok(entries.into_iter().all(|(module, source)| {
        crate::commands::interface_cache::read_manifest(&context.cache_dir, &module).is_some_and(
            |manifest| {
                manifest.source_hash == crate::commands::artifacts::fingerprint(source.as_bytes())
            },
        )
    }))
}

fn syntax_module_dependencies(syntax: &crate::terlan_syntax::SyntaxModuleOutput) -> Vec<String> {
    crate::formal_pipeline::source_dependency_modules(syntax)
        .into_iter()
        .collect()
}

/// Compiles every project module for directory and coverage test suites.
pub(super) fn compile_project_source_core_modules(
    context: &TestProjectContext,
    state: &CliState,
    active_tests: &[PathBuf],
    summaries: crate::formal_pipeline::LinkInterfaces,
) -> Result<Vec<TestCompiledModule>, ExitCode> {
    let mut compiled_paths = BTreeSet::new();
    for active_test in active_tests {
        let active_test = active_test.canonicalize().map_err(|error| {
            eprintln!(
                "cannot resolve active test {}: {error}",
                active_test.display()
            );
            ExitCode::from(1)
        })?;
        compiled_paths.insert(active_test);
    }
    let mut files_to_compile = Vec::new();
    for root in &context.compilation_source_roots {
        let files = match crate::formal_pipeline::terlan_sources_in_dir(root) {
            Ok(files) => files,
            Err(message) => {
                eprintln!("{message}");
                return Err(ExitCode::from(1));
            }
        };
        for file in files {
            let canonical = file.canonicalize().map_err(|error| {
                eprintln!("cannot resolve project source {}: {error}", file.display());
                ExitCode::from(1)
            })?;
            if !compiled_paths.insert(canonical) {
                continue;
            }
            files_to_compile.push(file);
        }
    }
    // Directory coverage still checks every implementation, even providers
    // outside the import closure. Only the prepared inputs are shared.
    let mut inputs = crate::formal_pipeline::FrontierInputs::default();
    for file in &files_to_compile {
        let source = crate::support::read_file(&file.to_string_lossy()).map_err(|message| {
            eprintln!("{message}");
            ExitCode::from(1)
        })?;
        inputs.capture(file, source);
    }
    let mut workers = summaries.into_workers(bounded_worker_limit());
    let paths = files_to_compile
        .iter()
        .map(PathBuf::as_path)
        .collect::<Vec<_>>();
    compile_frontier("project-complete", &paths, inputs, state, &mut workers)
}

/// One snapshot per interface publication. Each worker checks every assigned
/// body and the join rejects edits to the captured sources.
fn compile_frontier(
    phase: &str,
    paths: &[&Path],
    mut inputs: crate::formal_pipeline::FrontierInputs,
    state: &CliState,
    workers: &mut Vec<crate::formal_pipeline::LinkInterfaces>,
) -> Result<Vec<TestCompiledModule>, ExitCode> {
    let started = Instant::now();
    if let Some(cache_dir) = &state.cache_dir {
        inputs.load_bundle(cache_dir);
    }
    let inputs = std::sync::Arc::new(inputs);
    let worker_limit = workers.len();
    if state.timings {
        eprintln!(
            "terlc timing: test.{phase}.start: modules={} workers={} {}",
            paths.len(),
            worker_limit,
            crate::compiler_timings::memory_fields()
        );
    }
    let result = run_indexed_with_worker_states(paths, worker_limit, workers, |file, summaries| {
        summaries.with_frontier(&inputs, |summaries| {
            compile_project_source_core_module(file, state, summaries)
        })
    });
    if state.timings {
        eprintln!(
            "terlc timing: test.{phase}.finish: modules={} elapsed={}ms {}",
            paths.len(),
            started.elapsed().as_millis(),
            crate::compiler_timings::memory_fields()
        );
        inputs.report();
    }
    let modules = match result {
        Ok(modules) => modules,
        Err(ParallelTaskError::Task(exit_code)) => return Err(exit_code),
        Err(ParallelTaskError::WorkerPanicked) => {
            eprintln!("test project compilation worker panicked");
            return Err(ExitCode::from(1));
        }
    };
    inputs.validate().map_err(|message| {
        eprintln!("{message}");
        ExitCode::from(1)
    })?;
    Ok(modules)
}

/// Compiles only project modules reachable from focused test imports.
pub(super) fn compile_project_source_core_closure(
    context: &TestProjectContext,
    state: &CliState,
    active_tests: &[PathBuf],
    roots: &[&CoreModule],
    summaries: crate::formal_pipeline::LinkInterfaces,
) -> Result<Vec<TestCompiledModule>, ExitCode> {
    let mut active_paths = BTreeSet::new();
    for active_test in active_tests {
        active_paths.insert(active_test.canonicalize().map_err(|error| {
            eprintln!("cannot resolve active test: {error}");
            ExitCode::from(1)
        })?);
    }

    let mut sources = BTreeMap::new();
    for root in &context.compilation_source_roots {
        let files = crate::formal_pipeline::terlan_sources_in_dir(root).map_err(|message| {
            eprintln!("{message}");
            ExitCode::from(1)
        })?;
        for file in files {
            let module =
                crate::commands::source_layout::expected_module_name_for_source_path(root, &file)
                    .map_err(|message| {
                    eprintln!("{message}");
                    ExitCode::from(1)
                })?;
            let source = SourceModule {
                identity: module.clone(),
                root: root.clone(),
                path: file.clone(),
            };
            if let Some(previous) = sources.insert(module.clone(), source) {
                if previous.path.canonicalize().ok() != file.canonicalize().ok() {
                    eprintln!(
                        "duplicate project source module `{module}` at {} and {}",
                        previous.path.display(),
                        file.display()
                    );
                    return Err(ExitCode::from(1));
                }
            }
        }
    }
    let source_index =
        SourceModuleIndex::new(sources.values().cloned().collect()).map_err(|error| {
            eprintln!("focused test source index failed: {error}");
            ExitCode::from(1)
        })?;

    let mut pending = roots
        .iter()
        .flat_map(|core| &core.imports)
        .filter(|import| {
            matches!(
                import.kind,
                CoreImportKind::Module | CoreImportKind::TypeModule
            )
        })
        .map(|import| import.module.clone())
        .collect::<VecDeque<_>>();
    let mut seen = BTreeSet::new();
    let mut modules = Vec::new();
    // A frontier adds roots but does not end this link. Reuse only summaries
    // whose current provider path and source still match on each lookup.
    let worker_limit = bounded_worker_limit();
    let mut workers = summaries.into_workers(worker_limit);
    while !pending.is_empty() {
        let mut frontier = Vec::new();
        while let Some(module) = pending.pop_front() {
            if !seen.insert(module.clone()) {
                continue;
            }
            let Some(source) = sources.get(&module) else {
                continue;
            };
            if source
                .path
                .canonicalize()
                .ok()
                .is_some_and(|path| active_paths.contains(&path))
            {
                continue;
            }
            frontier.push(source.clone());
        }
        if frontier.is_empty() {
            break;
        }
        let inputs = prepare_frontier_interfaces(&frontier, &source_index, state)?;
        let paths = frontier
            .iter()
            .map(|source| source.path.as_path())
            .collect::<Vec<_>>();
        let compiled = compile_frontier("project-frontier", &paths, inputs, state, &mut workers)?;
        for compiled in compiled {
            pending.extend(
                compiled
                    .core
                    .imports
                    .iter()
                    .filter(|import| {
                        matches!(
                            import.kind,
                            CoreImportKind::Module | CoreImportKind::TypeModule
                        )
                    })
                    .map(|import| import.module.clone()),
            );
            modules.push(compiled);
        }
    }
    if state.timings {
        for worker in &workers {
            worker.report();
        }
    }
    modules.sort_by(|left, right| left.core.module.cmp(&right.core.module));
    Ok(modules)
}

/// Refreshes every provider interface before one parallel Core frontier starts.
///
/// Inputs:
/// - `frontier`: newly resolved source providers grouped by source root.
/// - `state`: the focused-test cache and incremental compiler policy.
///
/// Output:
/// - Success after every current interface is published, or the first
///   deterministic preparation failure.
///
/// Transformation:
/// - Expands every frontier through its current source-import closure and
///   prepares source-root groups serially before worker admission so a consumer
///   can never race or precede a provider interface.
fn prepare_frontier_interfaces(
    frontier: &[SourceModule],
    sources: &SourceModuleIndex,
    state: &CliState,
) -> Result<crate::formal_pipeline::FrontierInputs, ExitCode> {
    let (selected, inputs) = focused_cache::reachable(
        sources,
        frontier
            .iter()
            .map(|source| source.identity.clone())
            .collect(),
        state,
    )
    .map_err(|message| {
        eprintln!("focused test frontier closure failed: {message}");
        ExitCode::from(1)
    })?;
    let mut by_root = BTreeMap::<PathBuf, Vec<PathBuf>>::new();
    for source in selected {
        by_root.entry(source.root).or_default().push(source.path);
    }
    for (root, files) in by_root {
        if let Err(message) =
            crate::commands::build::prepare_frontier_sources(&root, state, files, Some(&inputs))
        {
            eprintln!("focused test frontier interface preparation failed: {message}");
            return Err(ExitCode::from(1));
        }
    }
    Ok(inputs)
}

fn compile_project_source_core_module(
    file: &Path,
    state: &CliState,
    summaries: &mut crate::formal_pipeline::LinkInterfaces,
) -> Result<TestCompiledModule, ExitCode> {
    let path = file.to_string_lossy().into_owned();
    let source = match summaries.source(file).map_or_else(
        || crate::support::read_file(&path),
        |text| Ok(text.to_owned()),
    ) {
        Ok(source) => source,
        Err(message) => {
            eprintln!("{message}");
            return Err(ExitCode::from(1));
        }
    };
    let compiled =
        crate::commands::build::vm_artifact::compile_checked_vm_artifacts_with_interfaces(
            &path,
            &source,
            state,
            test_target_profile_options(state, true),
            crate::formal_pipeline::InterfaceInputs::linked(state.cache_dir.as_deref(), summaries),
        )?;
    let native_debug =
        crate::commands::build::vm_artifact::native_debug::NativeDebugInput::capture_owned(
            path,
            source,
            &compiled.core,
            &compiled.syntax_output,
        );
    Ok(TestCompiledModule {
        core: compiled.core,
        native_debug,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn context(root: &Path, cache: &Path) -> TestProjectContext {
        TestProjectContext {
            project_root: root.to_path_buf(),
            cache_dir: cache.to_path_buf(),
            compilation_source_roots: vec![root.to_path_buf()],
            coverage_source_roots: vec![root.to_path_buf()],
            native_helper_candidates: Vec::new(),
        }
    }

    fn state(cache: &Path) -> CliState {
        CliState {
            cache_dir: Some(cache.to_path_buf()),
            incremental: true,
            ..CliState::default()
        }
    }

    fn cached(cache: &Path, module: &str) -> bool {
        crate::commands::interface_cache::read_interface(cache, module).is_some()
    }

    #[test]
    fn focused_interface_preparation_visits_only_the_import_closure() {
        let fixture = tempfile::tempdir().expect("focused closure fixture");
        let root = fixture.path().join("src");
        let cache = fixture.path().join("cache");
        fs::create_dir_all(root.join("app")).expect("source layout");
        fs::write(
            root.join("app/Reachable.terl"),
            "module app.Reachable.\nimport app.Transitive.\npub value(): Int -> Transitive.value().\n",
        )
        .expect("reachable source");
        fs::write(
            root.join("app/Transitive.terl"),
            "module app.Transitive.\npub value(): Int -> 7.\n",
        )
        .expect("transitive source");
        fs::write(
            root.join("app/Unused.terl"),
            "module app.Unused.\npub broken(: Int -> 0.\n",
        )
        .expect("invalid unused source");
        fs::write(
            root.join("app/Contract.terl"),
            "module app.Contract.\npub value(): Int -> 9.\n",
        )
        .expect("contract source");
        let source = concat!(
            "module app.FocusedTest.\n",
            "import app.Reachable.\n",
            "import app.Contract.\n",
            "@test\npub works(): Bool -> Reachable.value() == 7.\n",
        );

        prepare_project_source_interface_closure(
            &context(&root, &cache),
            &state(&cache),
            "FocusedTest.terl",
            source,
        )
        .expect("prepare focused closure");

        assert!(cached(&cache, "app.Reachable"));
        assert!(cached(&cache, "app.Transitive"));
        assert!(cached(&cache, "app.Contract"));
        assert!(!cached(&cache, "app.Unused"));
    }

    #[test]
    fn focused_interface_preparation_ignores_stale_dependency_manifest() {
        let fixture = tempfile::tempdir().expect("stale closure fixture");
        let root = fixture.path().join("src");
        let cache = fixture.path().join("cache");
        fs::create_dir_all(root.join("app")).expect("source layout");
        fs::create_dir_all(&cache).expect("cache layout");
        let consumer =
            "module app.Consumer.\nimport app.Current.\npub value(): Int -> Current.value().\n";
        fs::write(root.join("app/Consumer.terl"), consumer).expect("consumer source");
        fs::write(
            root.join("app/Current.terl"),
            "module app.Current.\npub value(): Int -> 7.\n",
        )
        .expect("current provider");
        let stale = crate::commands::artifacts::DependencyManifest {
            module: "app.Consumer".to_string(),
            syntax_contract_identity:
                crate::terlan_syntax::cached_canonical_terlan_syntax_contract_identity()
                    .expect("syntax identity"),
            source_hash: crate::commands::artifacts::fingerprint(consumer.as_bytes()),
            interface_hash: 1,
            interface_doc_hash: 2,
            dependencies: vec![("app.Obsolete".to_string(), 3)],
        };
        crate::commands::interface_cache::publish(
            &cache,
            &[crate::commands::interface_cache::InterfacePublication {
                module: "app.Consumer".to_string(),
                interface: "module app.Consumer. pub value(): Int.".to_string(),
                manifest: Some(stale),
            }],
        )
        .expect("stale dependency manifest");
        let source = concat!(
            "module app.FocusedTest.\n",
            "import app.Consumer.\n",
            "@test\npub works(): Bool -> Consumer.value() == 7.\n",
        );

        prepare_project_source_interface_closure(
            &context(&root, &cache),
            &state(&cache),
            "FocusedTest.terl",
            source,
        )
        .expect("prepare current focused closure");

        assert!(cached(&cache, "app.Current"));
        assert!(!cached(&cache, "app.Obsolete"));
    }

    #[test]
    fn focused_frontier_prepares_newly_discovered_provider_interfaces() {
        let fixture = tempfile::tempdir().expect("frontier closure fixture");
        let root = fixture.path().join("src");
        let cache = fixture.path().join("cache");
        fs::create_dir_all(root.join("app")).expect("source layout");
        let consumer_path = root.join("app/Consumer.terl");
        let provider_path = root.join("app/Provider.terl");
        fs::write(
            &consumer_path,
            "module app.Consumer.\nimport app.Provider.\npub value(): Int -> Provider.value().\n",
        )
        .expect("consumer source");
        fs::write(
            &provider_path,
            "module app.Provider.\npub value(): Int -> 7.\n",
        )
        .expect("provider source");
        let consumer = SourceModule {
            identity: "app.Consumer".to_string(),
            root: root.clone(),
            path: consumer_path,
        };
        let provider = SourceModule {
            identity: "app.Provider".to_string(),
            root,
            path: provider_path,
        };
        let sources = SourceModuleIndex::new(vec![consumer.clone(), provider])
            .expect("frontier source index");

        prepare_frontier_interfaces(&[consumer], &sources, &state(&cache))
            .expect("prepare frontier closure");

        assert!(cached(&cache, "app.Consumer"));
        assert!(cached(&cache, "app.Provider"));
    }

    #[test]
    fn focused_interface_preparation_visits_type_only_imports() {
        let fixture = tempfile::tempdir().expect("type import closure fixture");
        let root = fixture.path().join("src");
        let cache = fixture.path().join("cache");
        fs::create_dir_all(root.join("app")).expect("source layout");
        fs::write(
            root.join("app/Contract.terl"),
            "module app.Contract.\npub struct Contract { value: Int }.\n",
        )
        .expect("type provider source");
        let source = concat!(
            "module app.FocusedTest.\n",
            "import app.Contract.{Contract}.\n",
            "@test\npub works(): Bool -> true.\n",
        );

        prepare_project_source_interface_closure(
            &context(&root, &cache),
            &state(&cache),
            "FocusedTest.terl",
            source,
        )
        .expect("prepare type import closure");

        assert!(cached(&cache, "app.Contract"));
    }

    #[test]
    fn focused_interface_preparation_rejects_duplicate_modules() {
        let fixture = tempfile::tempdir().expect("duplicate closure fixture");
        let left = fixture.path().join("left");
        let right = fixture.path().join("right");
        let cache = fixture.path().join("cache");
        for root in [&left, &right] {
            fs::create_dir_all(root.join("app")).expect("source layout");
            fs::write(
                root.join("app/Shared.terl"),
                "module app.Shared.\npub value(): Int -> 1.\n",
            )
            .expect("duplicate source");
        }
        let mut context = context(&left, &cache);
        context.compilation_source_roots.push(right);
        let error = prepare_project_source_interface_closure(
            &context,
            &state(&cache),
            "FocusedTest.terl",
            "module app.FocusedTest.\nimport app.Shared.\n",
        )
        .expect_err("duplicate module must fail");
        assert!(error.contains("duplicate project source module `app.Shared`"));
    }

    #[test]
    fn focused_interface_preparation_expands_grouped_sibling_imports() {
        let fixture = tempfile::tempdir().expect("grouped import fixture");
        let root = fixture.path().join("src");
        let cache = fixture.path().join("cache");
        fs::create_dir_all(root.join("app")).expect("source layout");
        fs::write(
            root.join("app/Child.terl"),
            "module app.Child.\npub value(): Int -> 7.\n",
        )
        .expect("child source");
        let source = concat!(
            "module app.FocusedTest.\n",
            "import app.{Child}.\n",
            "@test\npub works(): Bool -> Child.value() == 7.\n",
        );

        prepare_project_source_interface_closure(
            &context(&root, &cache),
            &state(&cache),
            "FocusedTest.terl",
            source,
        )
        .expect("prepare grouped sibling closure");

        assert!(cached(&cache, "app.Child"));
    }

    #[test]
    fn focused_interface_preparation_follows_qualified_calls_without_imports() {
        let fixture = tempfile::tempdir().expect("qualified dependency fixture");
        let root = fixture.path().join("src");
        let cache = fixture.path().join("cache");
        fs::create_dir_all(root.join("app")).expect("source layout");
        for (name, source) in [
            (
                "Main",
                "module app.Main.\npub value(): Int -> app.Leaf.value().\n",
            ),
            ("Leaf", "module app.Leaf.\npub value(): Int -> 7.\n"),
            ("Unused", "module app.Unused.\npub broken(: Int -> 0.\n"),
        ] {
            fs::write(root.join(format!("app/{name}.terl")), source).expect("project source");
        }

        prepare_project_source_interface_closure(
            &context(&root, &cache),
            &state(&cache),
            "FocusedTest.terl",
            "module app.FocusedTest.\n@test\npub works(): Bool -> app.Main.value() == 7.\n",
        )
        .expect("prepare qualified dependency closure");

        assert!(cached(&cache, "app.Main"));
        assert!(cached(&cache, "app.Leaf"));
        assert!(!cached(&cache, "app.Unused"));
    }

    #[test]
    fn focused_import_syntax_errors_show_the_source_and_repair() {
        let fixture = tempfile::tempdir().expect("parse diagnostic fixture");
        let root = fixture.path().join("src");
        let cache = fixture.path().join("cache");
        fs::create_dir_all(root.join("app")).expect("source layout");
        let path = root.join("app/Main.terl");
        fs::write(&path, "module app.Main.\npub value(): Int -> 1").expect("source");

        let error = prepare_project_source_interface_closure(
            &context(&root, &cache),
            &state(&cache),
            "FocusedTest.terl",
            "module app.FocusedTest.\nimport app.Main.\n",
        )
        .expect_err("missing period must fail");

        assert!(
            error.contains("expected `.` after this declaration"),
            "{error}"
        );
        assert!(error.contains(&path.display().to_string()), "{error}");
        assert!(error.contains("pub value(): Int -> 1"), "{error}");
        assert!(!error.contains("Span {"), "{error}");
        assert!(!error.contains("Parse("), "{error}");

        let mut json_state = state(&cache);
        json_state.diagnostic_format = crate::DiagnosticFormat::Json;
        let json_error = prepare_project_source_interface_closure(
            &context(&root, &cache),
            &json_state,
            "FocusedTest.terl",
            "module app.FocusedTest.\nimport app.Main.\n",
        )
        .expect_err("JSON parse diagnostic must fail");
        let diagnostic: serde_json::Value =
            serde_json::from_str(&json_error).expect("JSON parse diagnostic");
        assert_eq!(diagnostic["kind"], "parse_error");
        assert_eq!(diagnostic["path"], path.display().to_string());
    }

    #[test]
    fn frontier_interfaces_refresh_all_roots_before_compilation() {
        let fixture = tempfile::tempdir().expect("frontier fixture");
        let cache = fixture.path().join("cache");
        let left = fixture.path().join("left");
        let right = fixture.path().join("right");
        fs::create_dir_all(left.join("app")).expect("left source layout");
        fs::create_dir_all(right.join("lib")).expect("right source layout");
        let left_file = left.join("app/Provider.terl");
        let right_file = right.join("lib/Provider.terl");
        fs::write(
            &left_file,
            "module app.Provider.\npub current_left(): Int -> 1.\n",
        )
        .expect("left provider");
        fs::write(
            &right_file,
            "module lib.Provider.\npub current_right(): Int -> 2.\n",
        )
        .expect("right provider");
        let frontier = vec![
            SourceModule {
                identity: "app.Provider".to_string(),
                root: left,
                path: left_file,
            },
            SourceModule {
                identity: "lib.Provider".to_string(),
                root: right,
                path: right_file,
            },
        ];
        let sources = SourceModuleIndex::new(frontier.clone()).expect("frontier source index");

        prepare_frontier_interfaces(&frontier, &sources, &state(&cache)).expect("prepare frontier");

        let left_interface =
            crate::commands::interface_cache::read_interface(&cache, "app.Provider")
                .expect("left prepared interface");
        let right_interface =
            crate::commands::interface_cache::read_interface(&cache, "lib.Provider")
                .expect("right prepared interface");
        assert!(left_interface.contains("current_left"));
        assert!(right_interface.contains("current_right"));
    }

    #[test]
    fn frontier_interface_failure_stops_worker_admission() {
        let fixture = tempfile::tempdir().expect("invalid frontier fixture");
        let cache = fixture.path().join("cache");
        let root = fixture.path().join("src");
        fs::create_dir_all(root.join("app")).expect("source layout");
        let file = root.join("app/Broken.terl");
        fs::write(&file, "module app.Broken.\npub broken(: Int -> 0.\n").expect("invalid source");
        let frontier = vec![SourceModule {
            identity: "app.Broken".to_string(),
            root,
            path: file,
        }];
        let sources = SourceModuleIndex::new(frontier.clone()).expect("frontier source index");

        assert_eq!(
            prepare_frontier_interfaces(&frontier, &sources, &state(&cache)).err(),
            Some(ExitCode::from(1))
        );
    }
}
