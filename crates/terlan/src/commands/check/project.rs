//! Project-wide checking from canonical `.terl` sources.

use std::collections::HashSet;
use std::path::Path;
use std::process::ExitCode;

use crate::commands::artifacts::{
    collect_syntax_dependency_hashes, fingerprint, DependencyManifest,
};
use crate::commands::source_layout::validate_module_layout;
use crate::formal_pipeline::{
    compile_syntax_module_with_interfaces, parse_source_as_syntax_output,
    terlan_check_sources_in_dir, ModuleSource,
};
use crate::terlan_syntax::SyntaxSourceKind;
use crate::validation::target_profile::{TargetInferenceInput, TargetProfileCheckOptions};
use crate::CliState;

use super::command::{effective_check_target_profile_from_input, finish_check};

/// Checks project sources and publishes their binary interface bundle.
pub(super) fn run(
    path: &str,
    state: CliState,
    manifests: Option<&Path>,
    interfaces_only: bool,
) -> ExitCode {
    run_with_roots(path, state, manifests, interfaces_only, None)
}

pub(super) fn run_with_roots(
    path: &str,
    state: CliState,
    manifests: Option<&Path>,
    interfaces_only: bool,
    resolved_roots: Option<&[std::path::PathBuf]>,
) -> ExitCode {
    let root = Path::new(path);
    let cache_dir = state
        .cache_dir
        .clone()
        .unwrap_or_else(|| root.join(".terlan"));
    let files = match terlan_check_sources_in_dir(root) {
        Ok(files) => files,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    if !interfaces_only {
        return super::directory::run_check_dir(path, state, manifests, resolved_roots);
    }
    let mut inputs = Vec::new();
    for file in files {
        let source = match crate::support::read_file(&file.to_string_lossy()) {
            Ok(source) => source,
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
        };
        let syntax = match parse_source_as_syntax_output(&file.to_string_lossy(), &source) {
            Ok(syntax) => syntax,
            Err(_) => {
                let result = compile_syntax_module_with_interfaces(
                    ModuleSource::Text(&file.to_string_lossy(), &source),
                    state.diagnostic_format,
                    crate::formal_pipeline::InterfaceInputs::new(None, None),
                    state.native_policy,
                    state.target_profile,
                    TargetProfileCheckOptions::default(),
                );
                let module = crate::commands::source_layout::expected_module_name_for_source_path(
                    root, &file,
                )
                .unwrap_or_else(|_| "unparsed".to_string());
                let manifest = manifests
                    .map(|root| super::directory::check_dir_phase_manifest_path(root, &module));
                return finish_check(
                    &file.to_string_lossy(),
                    fingerprint(source.as_bytes()),
                    &state,
                    manifest.as_deref(),
                    result,
                );
            }
        };
        if let Err(message) = validate_module_layout(root, &file, &syntax.module_name) {
            crate::support::emit_diagnostic(
                "module_layout_error",
                &message,
                &file.to_string_lossy(),
                0,
                0,
                state.diagnostic_format,
            );
            return ExitCode::from(1);
        }
        inputs.push((file, source, syntax));
    }
    let syntax_cache = crate::formal_pipeline::source_artifacts::open(&cache_dir);
    let dependencies = match super::dependencies::source_interfaces(
        root,
        resolved_roots,
        syntax_cache.as_ref(),
        &state,
    ) {
        Ok(dependencies) => dependencies,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    if !super::dependencies::valid_dependencies(
        inputs.iter().map(|(_, _, syntax)| syntax),
        &dependencies,
        &state,
    ) {
        return ExitCode::from(1);
    }
    let source_graph = crate::formal_pipeline::interface_graph::SourceInterfaceGraph::collect(
        inputs
            .iter()
            .map(|(path, _, syntax)| (path.as_path(), syntax))
            .chain(
                dependencies
                    .iter()
                    .map(|(path, syntax)| (path.as_path(), syntax)),
            ),
        Some(&cache_dir),
        syntax_cache.as_ref(),
    );
    let target = match effective_check_target_profile_from_input(
        TargetInferenceInput::from_syntax_modules(inputs.iter().map(|(_, _, syntax)| syntax)),
        state.target_profile,
    ) {
        Ok(target) => target,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    if let Some(directory) = manifests.filter(|path| path.extension().is_none()) {
        if let Err(error) = std::fs::create_dir_all(directory) {
            eprintln!("cannot create phase manifest directory: {error}");
            return ExitCode::from(1);
        }
    }
    inputs.sort_by_key(|(path, _, _)| path.clone());
    let mut failed = false;
    let mut publications = Vec::new();
    for input in inputs {
        let result = compile_syntax_module_with_interfaces(
            ModuleSource::Prepared(&input),
            state.diagnostic_format,
            crate::formal_pipeline::InterfaceInputs::new(Some(&cache_dir), Some(&source_graph)),
            state.native_policy,
            target,
            TargetProfileCheckOptions::default(),
        );
        let (file, source, syntax) = input;
        if !interfaces_only {
            let interface = result
                .checked_interface
                .as_ref()
                .map(|checked| &checked.interface)
                .or_else(|| {
                    result
                        .artifacts
                        .as_ref()
                        .map(|checked| &checked.core.interface)
                });
            if let Some(interface) = interface {
                let manifest = DependencyManifest {
                    module: syntax.module_name.clone(),
                    syntax_contract_identity: syntax.syntax_contract.clone(),
                    source_hash: fingerprint(source.as_bytes()),
                    interface_hash: fingerprint(
                        interface.to_terlan_interface_type_text().as_bytes(),
                    ),
                    interface_doc_hash: fingerprint(
                        interface.to_terlan_interface_doc_text().as_bytes(),
                    ),
                    dependencies: collect_syntax_dependency_hashes(
                        &syntax,
                        source_graph.interfaces(),
                        Some(&file),
                        None,
                    ),
                };
                publications.push((
                    syntax.module_name.clone(),
                    interface.to_terlan_interface_text(),
                    manifest,
                ));
            }
        }
        let manifest = manifests.map(|root| {
            let name = if syntax.source_kind == SyntaxSourceKind::Interface {
                format!("{}.interface", syntax.module_name)
            } else {
                syntax.module_name.clone()
            };
            super::directory::check_dir_phase_manifest_path(root, &name)
        });
        if finish_check(
            &file.to_string_lossy(),
            fingerprint(source.as_bytes()),
            &state,
            manifest.as_deref(),
            result,
        ) != ExitCode::SUCCESS
        {
            failed = true;
        }
    }
    if failed {
        ExitCode::from(1)
    } else {
        if !interfaces_only {
            let cache = state
                .cache_dir
                .as_ref()
                .cloned()
                .unwrap_or_else(|| root.join(".terlan"));
            if let Err(error) = std::fs::create_dir_all(&cache) {
                eprintln!("cannot create interface cache: {error}");
                return ExitCode::from(1);
            }
            let publications = publications
                .into_iter()
                .map(|(module, interface, manifest)| {
                    crate::commands::interface_cache::InterfacePublication {
                        module,
                        interface,
                        manifest: Some(manifest),
                    }
                })
                .collect::<Vec<_>>();
            if let Err(error) = crate::commands::interface_cache::publish(&cache, &publications) {
                eprintln!("cannot publish checked interfaces: {error}");
                return ExitCode::from(1);
            }
        }
        ExitCode::SUCCESS
    }
}

/// Checks selected project-owned files against one shared project source graph.
///
/// Check every reachable source once. An unchanged provider interface cannot
/// certify its implementation. Only selected inputs request phase manifests.
pub(super) fn run_selected(
    project_root: &Path,
    selected_paths: &[String],
    mut state: CliState,
    manifests: Option<&Path>,
) -> ExitCode {
    let timings = state.timings;
    let started = std::time::Instant::now();
    let mut previous = started;
    let mut mark = |phase: &str| {
        if timings {
            let now = std::time::Instant::now();
            eprintln!(
                "terlc timing: check.{phase}: +{}ms total={}ms {}",
                now.duration_since(previous).as_millis(),
                now.duration_since(started).as_millis(),
                crate::compiler_timings::memory_fields(),
            );
            previous = now;
        }
    };
    let manifest_path = project_root.join("terlan.toml");
    let manifest =
        match crate::commands::build::project_manifest::read_project_manifest(&manifest_path) {
            Ok(manifest) => manifest,
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
        };
    let cache_dir = state
        .cache_dir
        .clone()
        .unwrap_or_else(|| project_root.join(".terlan"));
    state.cache_dir = Some(cache_dir.clone());
    let selected = match selected_paths
        .iter()
        .map(|path| {
            Path::new(path)
                .canonicalize()
                .map_err(|error| format!("cannot resolve selected check path {path}: {error}"))
        })
        .collect::<Result<HashSet<_>, _>>()
    {
        Ok(selected) => selected,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };

    let roots = match crate::commands::build::project_check_source_roots(project_root, &manifest) {
        Ok(roots) => roots,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    mark("source-roots");
    let file_manifest = manifests.filter(|path| path.extension().is_some());
    let inputs = match super::selected_sources::collect(&roots, &selected, &state, file_manifest) {
        Ok(inputs) => inputs,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    mark("source-inputs");
    if inputs
        .iter()
        .filter(|(path, _, _)| selected.contains(path))
        .count()
        != selected.len()
    {
        eprintln!("not every selected check path belongs to the prepared project graph");
        return ExitCode::from(1);
    }
    if !super::dependencies::valid_provider_headers(
        inputs
            .iter()
            .filter(|(path, _, _)| selected.contains(path))
            .map(|(_, _, syntax)| syntax),
        inputs
            .iter()
            .filter(|(path, _, _)| !selected.contains(path))
            .map(|(path, _, syntax)| (path.as_path(), syntax)),
        &state,
    ) {
        return ExitCode::from(1);
    }
    let syntax_cache = crate::formal_pipeline::source_artifacts::open(&cache_dir);
    let target = match effective_check_target_profile_from_input(
        TargetInferenceInput::from_syntax_modules(inputs.iter().map(|(_, _, syntax)| syntax)),
        state.target_profile,
    ) {
        Ok(target) => target,
        Err(message) => {
            if let Some((path, source, _)) =
                inputs.iter().find(|(path, _, _)| selected.contains(path))
            {
                return super::command::target_error(
                    &path.to_string_lossy(),
                    fingerprint(source.as_bytes()),
                    file_manifest,
                    message,
                );
            }
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    if let Some(directory) = manifests.filter(|path| path.extension().is_none()) {
        if let Err(error) = std::fs::create_dir_all(directory) {
            eprintln!("cannot create phase manifest directory: {error}");
            return ExitCode::from(1);
        }
    }

    let closure = crate::formal_pipeline::interface_graph::evidence::Selected {
        sources: &inputs,
        roots: &roots,
        cache_dir: &cache_dir,
        cache: syntax_cache.as_ref(),
        native_policy: state.native_policy.as_str(),
        target: target.as_str(),
        timings,
    };
    let result = closure.check(
        |path| state.trace_invalidation || (manifests.is_some() && selected.contains(path)),
        |source_graph, silent| {
            // Inputs already have canonical path order. Retire dependencies before
            // publishing a successful manifest for any selected file.
            let mut ordered = (0..inputs.len())
                .filter(|&i| !silent[i])
                .collect::<Vec<_>>();
            ordered.sort_by_key(|&i| {
                let (path, _, syntax) = &inputs[i];
                (
                    selected.contains(path),
                    syntax.source_kind != SyntaxSourceKind::Interface,
                )
            });
            let count = ordered.len();
            let mut progress = std::time::Instant::now();
            let outcome = check_in_order(
                count,
                crate::compiler_workers::limit(count, 4),
                |index| {
                    compile_syntax_module_with_interfaces(
                        ModuleSource::Prepared(&inputs[ordered[index]]),
                        state.diagnostic_format,
                        crate::formal_pipeline::InterfaceInputs::new(
                            Some(&cache_dir),
                            Some(source_graph),
                        ),
                        state.native_policy,
                        target,
                        TargetProfileCheckOptions::default(),
                    )
                },
                |index, result| {
                    let (file, source, syntax) = &inputs[ordered[index]];
                    silent[ordered[index]] =
                        result.graph_only && result.typecheck_diagnostics.is_empty();
                    let manifest = manifests
                        .filter(|root| {
                            selected.contains(file)
                                || (root.extension().is_some()
                                    && result.exit_code != ExitCode::SUCCESS)
                        })
                        .map(|root| {
                            if root.extension().is_some() {
                                return root.to_owned();
                            }
                            let name = if file
                                .extension()
                                .is_some_and(|extension| extension == "terls")
                            {
                                file.file_stem()
                                    .and_then(|stem| stem.to_str())
                                    .unwrap_or("script")
                                    .to_string()
                            } else if syntax.source_kind == SyntaxSourceKind::Interface {
                                format!("{}.interface", syntax.module_name)
                            } else {
                                syntax.module_name.clone()
                            };
                            super::directory::check_dir_phase_manifest_path(root, &name)
                        });
                    let status = finish_check(
                        &file.to_string_lossy(),
                        fingerprint(source.as_bytes()),
                        &state,
                        manifest.as_deref(),
                        result,
                    );
                    if timings && (progress.elapsed().as_secs() >= 5 || index + 1 == count) {
                        eprintln!(
                            "terlc timing: check.selected: complete={} remaining={} {}",
                            index + 1,
                            count - index - 1,
                            crate::compiler_timings::memory_fields(),
                        );
                        progress = std::time::Instant::now();
                    }
                    status == ExitCode::SUCCESS
                },
            );
            match outcome {
                Ok(true) => Ok(()),
                Ok(false) => Err(ExitCode::from(1)),
                Err(error) => {
                    eprintln!("{error}");
                    Err(ExitCode::from(1))
                }
            }
        },
    );
    result.map_or_else(|exit| exit, |()| ExitCode::SUCCESS)
}

/// Transfer each checked module to the manifest writer in source order.
/// One rendezvous per worker bounds live outputs to the workers plus the
/// current result. Dropping the receivers on failure releases blocked sends.
pub(super) fn check_in_order<T: Send>(
    count: usize,
    workers: usize,
    compile: impl Fn(usize) -> T + Sync,
    mut finish: impl FnMut(usize, T) -> bool,
) -> Result<bool, String> {
    if workers <= 1 {
        return Ok((0..count).all(|index| finish(index, compile(index))));
    }
    std::thread::scope(|scope| {
        let mut streams = Vec::with_capacity(workers);
        for worker in 0..workers {
            let (sender, receiver) = std::sync::mpsc::sync_channel(0);
            let compile = &compile;
            crate::compiler_workers::spawn_scoped(
                scope,
                format!("terlc-check-{worker}"),
                move || {
                    for index in (worker..count).step_by(workers) {
                        if sender.send(compile(index)).is_err() {
                            break;
                        }
                    }
                },
            )?;
            streams.push(receiver);
        }
        for index in 0..count {
            let result = streams[index % workers]
                .recv()
                .map_err(|_| format!("selected check worker stopped before input {index}"))?;
            if !finish(index, result) {
                return Ok(false);
            }
        }
        Ok(true)
    })
}
