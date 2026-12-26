use super::*;
use crate::commands::source_closure::{SourceModule, SourceModuleIndex};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_BUILD_OUTPUT_TEMPORARY_ATTEMPTS: usize = 64;
static NEXT_BUILD_OUTPUT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

/// Resolves source roots for a Terlan VM directory build.
///
/// Inputs:
/// - `dir`: build directory.
///
/// Output:
/// - Source root build units with optional package-root validation metadata.
///
/// Transformation:
/// - Uses project manifest metadata when available and falls back to a plain
///   single-root build otherwise.
pub(in crate::commands::build) fn terlan_vm_source_roots_for_directory(
    dir: &Path,
) -> Result<Vec<source_roots::SourceRootBuildUnit>, String> {
    directory_source_roots(dir, resolve_project_build_roots)
}

pub(in crate::commands::build) fn directory_source_roots(
    dir: &Path,
    resolve: fn(
        &Path,
        &project_manifest::ProjectManifest,
    ) -> Result<metadata::ProjectBuildRoots, String>,
) -> Result<Vec<source_roots::SourceRootBuildUnit>, String> {
    let manifest_path = project_manifest_path(dir);
    if manifest_path.is_file() {
        let manifest = project_manifest::read_project_manifest(&manifest_path)?;
        if let Some(message) = reserved_project_artifact_build_error(&manifest) {
            return Err(message);
        }
        let roots = resolve(dir, &manifest)?;
        return Ok(roots
            .source_roots
            .into_iter()
            .map(|root| source_roots::SourceRootBuildUnit {
                path: root.path,
                package_path: Some(root.package_path),
            })
            .collect());
    }

    Ok(vec![source_roots::SourceRootBuildUnit {
        path: dir.to_path_buf(),
        package_path: None,
    }])
}

/// Return the exact files used for VM emission so packaging can select
/// native providers without parsing the same transitive imports again.
pub(in crate::commands::build) fn build_terlan_vm_source_roots(
    source_roots: &[source_roots::SourceRootBuildUnit],
    state: &CliState,
    policy: crate::compiler::native_ir::NativeCodegenPolicy,
) -> Result<Vec<PathBuf>, ExitCode> {
    let entry_module = project_main_module(source_roots);
    let prepared = match entry_module.as_deref() {
        Some(entry) => prepare_source_roots_build_for_entry(source_roots, state, entry),
        None => source_root_package_closure(source_roots, state)
            .map_err(|message| {
                eprintln!("{message}");
                ExitCode::from(1)
            })
            .and_then(|files| prepare_selected_source_roots_build(source_roots, state, files)),
    };
    let (files, directory_state) = prepared?;
    let result = if let Some(entry_module) = &entry_module {
        vm_artifact::build_vm_application_artifacts_with_entry(
            &files,
            &directory_state,
            policy,
            entry_module,
        )
    } else {
        vm_artifact::build_vm_application_artifacts(&files, &directory_state, policy)
    };
    let executable = result.map_err(BuildOneError::into_exit_code)?;
    // Packages without main may expose several independent library or service roots.
    Ok(if entry_module.is_some() {
        executable
    } else {
        files
    })
}

/// Links a script with only the implementation modules its imports reach.
pub(super) fn build_script_source_closure(
    canonical_source: &Path,
    source_roots: &[source_roots::SourceRootBuildUnit],
    imports: Vec<String>,
    state: &CliState,
    policy: crate::compiler::native_ir::NativeCodegenPolicy,
) -> Result<Vec<PathBuf>, BuildOneError> {
    let files =
        source_root_import_closure(source_roots, imports, state).map_err(BuildOneError::Message)?;
    let (mut files, file_state) = prepare_selected_source_roots_build(source_roots, state, files)
        .map_err(BuildOneError::Exit)?;
    if !files.iter().any(|path| path == canonical_source) {
        files.push(canonical_source.to_path_buf());
    }
    vm_artifact::build_vm_application_artifacts_with_entry(
        &files,
        &file_state,
        policy,
        &crate::formal_pipeline::script_module_name(canonical_source),
    )
}

/// Selects implementation sources reachable from one application entry.
///
/// Inputs:
/// - `source_roots`: resolved project source roots.
/// - `entry_module`: canonical module identity of the executable entry.
///
/// Output:
/// - Deterministic transitive implementation-source closure rooted at the
///   entry, or a source-layout, duplicate-module, read, or parse diagnostic.
///
/// Transformation:
/// - Indexes source paths without parsing unreachable modules, then follows
///   module and selected-item provider imports breadth-first. Asset imports and
///   external modules are deliberately outside this project-source closure.
pub(in crate::commands::build) fn source_root_entry_closure(
    source_roots: &[source_roots::SourceRootBuildUnit],
    entry_module: &str,
    state: &CliState,
) -> Result<Vec<PathBuf>, String> {
    let selected = source_root_import_closure(source_roots, vec![entry_module.to_string()], state)?;
    if selected.is_empty() {
        return Err(format!(
            "application entry module `{entry_module}` is absent from configured source roots"
        ));
    }
    Ok(selected)
}

/// Selects project implementations reachable from initial module imports.
pub(in crate::commands::build) fn source_root_import_closure(
    source_roots: &[source_roots::SourceRootBuildUnit],
    initial_imports: Vec<String>,
    state: &CliState,
) -> Result<Vec<PathBuf>, String> {
    let mut modules = Vec::new();
    for root in source_roots {
        for path in crate::formal_pipeline::terlan_sources_in_dir(&root.path)? {
            let identity = crate::commands::source_layout::expected_module_name_for_source_path(
                &root.path, &path,
            )?;
            modules.push(SourceModule {
                identity,
                root: root.path.clone(),
                path,
            });
        }
    }
    let modules = SourceModuleIndex::new(modules).map_err(|error| error.to_string())?;
    // Persist source declarations only. Each invocation rebuilds the index,
    // resolves optional providers and rejects duplicate module identities.
    let started = std::time::Instant::now();
    let cache = source_roots::incremental_source_cache(state);
    let mut scan = cache.as_ref().map(|cache| cache.scan());
    let mut hits = 0usize;
    let selected = modules.transitive_closure(initial_imports, &mut |module| {
        let path = module.path.to_string_lossy();
        let source = crate::support::read_file(&path)?;
        let diagnostic = |error: crate::terlan_syntax::ebnf::EbnfCompileError| {
            crate::formal_pipeline::render_source_parse_error(
                &path,
                &error,
                state.diagnostic_format,
            )
        };
        let Some(scan) = scan.as_mut() else {
            let syntax = crate::formal_pipeline::parse_source_as_syntax_output(&path, &source)
                .map_err(diagnostic)?;
            return Ok(
                crate::commands::source_layout::syntax_module_source_provider_identities(&syntax),
            );
        };
        let (imports, status) =
            crate::formal_pipeline::FrontierInputs::cached_imports(scan, &module.path, &source)
                .map_err(diagnostic)?;
        hits += usize::from(status == terlan_source_cache::CacheStatus::Hit);
        Ok(imports)
    })?;
    if let Some(scan) = scan {
        scan.finish();
    }
    if state.timings {
        eprintln!(
            "terlc timing: vm.import-closure: modules={} hits={hits} elapsed={}ms",
            selected.len(),
            started.elapsed().as_millis()
        );
    }
    Ok(selected.into_iter().map(|module| module.path).collect())
}

/// Selects the implementation closure owned by the root package.
///
/// Inputs:
/// - `source_roots`: dependency roots followed by the root package's roots.
///
/// Output:
/// - Every root-package module plus only its transitively imported providers.
///
/// Transformation:
/// - Uses the final root's package namespace to distinguish project modules
///   from dependency modules. Projects without package metadata retain the
///   plain-directory behavior of selecting every discovered source.
pub(in crate::commands::build) fn source_root_package_closure(
    source_roots: &[source_roots::SourceRootBuildUnit],
    state: &CliState,
) -> Result<Vec<PathBuf>, String> {
    let Some(root_package) = source_roots
        .last()
        .and_then(|root| root.package_path.as_ref())
    else {
        let mut files = Vec::new();
        for root in source_roots {
            files.extend(crate::formal_pipeline::terlan_sources_in_dir(&root.path)?);
        }
        files.sort();
        return Ok(files);
    };
    let mut initial_modules = Vec::new();
    for root in source_roots
        .iter()
        .filter(|root| root.package_path.as_ref() == Some(root_package))
    {
        for path in crate::formal_pipeline::terlan_sources_in_dir(&root.path)? {
            initial_modules.push(
                crate::commands::source_layout::expected_module_name_for_source_path(
                    &root.path, &path,
                )?,
            );
        }
    }
    source_root_import_closure(source_roots, initial_modules, state)
}

/// Prepares only the project sources reachable from an executable entry.
pub(in crate::commands::build) fn prepare_source_roots_build_for_entry(
    source_roots: &[source_roots::SourceRootBuildUnit],
    state: &CliState,
    entry_module: &str,
) -> Result<(Vec<PathBuf>, CliState), ExitCode> {
    let files =
        source_root_entry_closure(source_roots, entry_module, state).map_err(|message| {
            eprintln!("{message}");
            ExitCode::from(1)
        })?;
    prepare_selected_source_roots_build(source_roots, state, files)
}

/// Prepares an already-selected source closure and its current interfaces.
pub(in crate::commands::build) fn prepare_selected_source_roots_build(
    source_roots: &[source_roots::SourceRootBuildUnit],
    state: &CliState,
    files: Vec<PathBuf>,
) -> Result<(Vec<PathBuf>, CliState), ExitCode> {
    for root in source_roots {
        if let Some(package_path) = root.package_path.as_deref() {
            for file in files.iter().filter(|file| file.starts_with(&root.path)) {
                validate_project_source_package_root(&root.path, file, package_path).map_err(
                    |message| {
                        eprintln!("{message}");
                        ExitCode::from(1)
                    },
                )?;
            }
        }
    }

    let mut directory_state = state.clone();
    if directory_state.cache_dir.is_none() {
        directory_state.cache_dir = Some(state.out_dir.join(".terlan"));
    }
    let mut selected_by_root = BTreeMap::<PathBuf, Vec<PathBuf>>::new();
    for file in &files {
        let Some(root) = source_roots
            .iter()
            .find(|root| file.starts_with(&root.path))
        else {
            eprintln!(
                "reachable source {} is outside configured source roots",
                file.display()
            );
            return Err(ExitCode::from(1));
        };
        selected_by_root
            .entry(root.path.clone())
            .or_default()
            .push(file.clone());
    }
    for root in source_roots {
        let Some(selected) = selected_by_root.remove(&root.path) else {
            continue;
        };
        source_roots::prepare_source_interfaces(&root.path, &directory_state, selected).map_err(
            |message| {
                eprintln!("{message}");
                ExitCode::from(1)
            },
        )?;
    }
    Ok((files, directory_state))
}

/// Emits Wasm core artifacts for all files in source roots.
///
/// Inputs:
/// - `source_roots`: resolved source roots with optional package-root checks.
/// - `state`: global CLI state used by Wasm artifact emission.
///
/// Output:
/// - CLI exit code representing source-root Wasm artifact emission.
///
/// Transformation:
/// - Reuses the same source discovery, package-root validation, and interface
///   preparation as VM artifact builds, but writes `.wasm` and `.wasm.json`
///   outputs through the Wasm artifact path.
pub(in crate::commands::build) fn run_wasm_core_source_roots_build(
    source_roots: &[source_roots::SourceRootBuildUnit],
    state: &CliState,
) -> ExitCode {
    run_source_roots_build(
        source_roots,
        state,
        wasm_artifact::build_one_wasm_core_artifact,
    )
}

/// Emits artifacts for all files in source roots with a selected builder.
///
/// Inputs:
/// - `source_roots`: resolved source roots with optional package-root checks.
/// - `state`: global CLI state used by artifact emission.
/// - `build_one`: artifact builder for one source file.
///
/// Output:
/// - CLI exit code representing source-root artifact emission.
///
/// Transformation:
/// - Centralizes directory source discovery, package-root validation, interface
///   preparation, and cache-dir setup so backend-specific artifact paths do not
///   duplicate compiler orchestration.
pub(in crate::commands::build) fn run_source_roots_build(
    source_roots: &[source_roots::SourceRootBuildUnit],
    state: &CliState,
    build_one: BuildOneArtifactFn,
) -> ExitCode {
    let (files, directory_state) = match prepare_source_roots_build(source_roots, state) {
        Ok(prepared) => prepared,
        Err(status) => return status,
    };
    for file in files {
        let file = file.to_string_lossy().to_string();
        if let Err(err) = build_one(&file, &directory_state) {
            return err.into_exit_code();
        }
    }
    ExitCode::SUCCESS
}

pub(in crate::commands::build) fn prepare_source_roots_build(
    source_roots: &[source_roots::SourceRootBuildUnit],
    state: &CliState,
) -> Result<(Vec<PathBuf>, CliState), ExitCode> {
    let mut files = Vec::new();
    for root in source_roots {
        let root_files = match crate::formal_pipeline::terlan_sources_in_dir(&root.path) {
            Ok(root_files) => root_files,
            Err(message) => {
                eprintln!("{message}");
                return Err(ExitCode::from(1));
            }
        };
        if root_files.is_empty() {
            source_roots::report_empty_source_root(&root.path);
            return Err(ExitCode::from(1));
        }
        if let Some(package_path) = root.package_path.as_deref() {
            for file in &root_files {
                if let Err(message) =
                    validate_project_source_package_root(&root.path, file, package_path)
                {
                    eprintln!("{message}");
                    return Err(ExitCode::from(1));
                }
            }
        }
        files.extend(root_files);
    }

    let mut directory_state = state.clone();
    if directory_state.cache_dir.is_none() {
        directory_state.cache_dir = Some(state.out_dir.join(".terlan"));
    }
    for root in source_roots {
        if let Err(message) =
            source_roots::prepare_source_root_interfaces(&root.path, &directory_state)
        {
            eprintln!("{message}");
            return Err(ExitCode::from(1));
        }
    }
    Ok((files, directory_state))
}

/// Returns a stable diagnostic for project artifact families not owned by the
/// compiler-owned VM build path.
///
/// Inputs:
/// - Parsed project manifest.
///
/// Output:
/// - `Some(String)` when the manifest selected a reserved Wasm/WASI artifact.
/// - `None` for current compiler-owned artifact modes.
///
/// Transformation:
/// - Keeps reserved future target artifacts independent from build execution
///   until replacement dispatch gates are implemented.
pub(in crate::commands::build) fn reserved_project_artifact_build_error(
    manifest: &project_manifest::ProjectManifest,
) -> Option<String> {
    match manifest.artifact {
        project_manifest::ProjectArtifactKind::TerlanVm
        | project_manifest::ProjectArtifactKind::Library
        | project_manifest::ProjectArtifactKind::WasmCore => None,
        project_manifest::ProjectArtifactKind::WasmBrowser
        | project_manifest::ProjectArtifactKind::WasmComponent => Some(format!(
            "terlc build artifact `{}` is reserved for the Wasm target family but is not implemented yet",
            manifest.artifact.as_str()
        )),
        project_manifest::ProjectArtifactKind::WasiCli
        | project_manifest::ProjectArtifactKind::WasiHttp
        | project_manifest::ProjectArtifactKind::WasiWorker => Some(format!(
            "terlc build artifact `{}` is reserved for the WASI target family but is not implemented yet",
            manifest.artifact.as_str()
        )),
    }
}

/// Computes the canonical project manifest path for a build directory.
///
/// Inputs:
/// - `dir`: directory passed to `terlc build`.
///
/// Output:
/// - Path to the package/project manifest candidate inside `dir`.
///
/// Transformation:
/// - Appends the canonical manifest filename without reading or parsing it so
///   directory builds can reject project manifests before silently treating
///   them as plain source roots.
pub(in crate::commands::build) fn project_manifest_path(dir: &Path) -> PathBuf {
    dir.join(TERLAN_PROJECT_MANIFEST_FILE)
}

/// Converts a filesystem path into the portable manifest representation.
///
/// Inputs:
/// - `path`: generated artifact path.
///
/// Output:
/// - Lossy UTF-8 string with `/` separators suitable for JSON manifests.
///
/// Transformation:
/// - Converts the host-native separator to `/` so package metadata remains
///   consumable on every supported host.
pub(in crate::commands::build) fn path_to_manifest_string(path: &Path) -> String {
    path.to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

/// Writes one build output file.
///
/// Inputs:
/// - `path`: output path to write.
/// - `bytes`: file contents.
/// - `incremental`: whether unchanged files may be left untouched.
///
/// Output:
/// - `Ok(())` after the file exists with the requested contents.
/// - `Err(message)` when the write fails.
///
/// Transformation:
/// - Preserves incremental no-op behavior, then writes and synchronizes a
///   private same-directory file before one atomic replacement. A compiler
///   abort therefore leaves either the old complete artifact or the new one,
///   never a truncated cache entry.
pub(in crate::commands::build) fn write_build_file(
    path: &Path,
    bytes: &[u8],
    incremental: bool,
) -> Result<(), String> {
    if incremental && fs::read(path).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    let parent = path
        .parent()
        .ok_or_else(|| format!("failed to write {}: output has no parent", path.display()))?;
    let name = path.file_name().ok_or_else(|| {
        format!(
            "failed to write {}: output has no file name",
            path.display()
        )
    })?;
    let mut temporary = None;
    for _ in 0..MAX_BUILD_OUTPUT_TEMPORARY_ATTEMPTS {
        let id = NEXT_BUILD_OUTPUT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".{}.{}.{}.tmp",
            name.to_string_lossy(),
            std::process::id(),
            id
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                temporary = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!("failed to write {}: {error}", path.display()));
            }
        }
    }
    let (temporary_path, mut file) = temporary.ok_or_else(|| {
        format!(
            "failed to write {}: exhausted temporary names",
            path.display()
        )
    })?;
    let publish = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            fs::rename(&temporary_path, path)
        });
    if let Err(error) = publish {
        let _ = fs::remove_file(&temporary_path);
        return Err(format!("failed to write {}: {error}", path.display()));
    }
    Ok(())
}

/// Copies the compiler-paired VM runtime into the executable package bundle.
pub(in crate::commands::build) fn copy_bundled_terlan_vm_runner(
    destination: &Path,
) -> Result<(), String> {
    let source = terlan_vm_runner_source_path()?;
    copy_bundled_vm_runtime(&source, destination, "terlan-vm runtime")
}

pub(in crate::commands::build) fn copy_bundled_vm_runtime(
    source: &Path,
    destination: &Path,
    label: &str,
) -> Result<(), String> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            format!(
                "failed to create VM runtime bundle directory `{}`: {err}",
                parent.display()
            )
        })?;
    }
    fs::copy(source, destination).map_err(|err| {
        format!(
            "failed to bundle {label} from `{}` to `{}`: {err}",
            source.display(),
            destination.display()
        )
    })?;
    set_launcher_executable(destination)
}

/// Resolves the VM runtime paired with this compiler.
pub(in crate::commands::build) fn terlan_vm_runner_source_path() -> Result<PathBuf, String> {
    if let Some(runner) = crate::command_tools::package_runner() {
        return runner.map_err(|error| error.to_string());
    }
    paired_vm_runtime_path("TERLAN_VM_RUNNER", terlan_vm_runner_name())
}

pub(in crate::commands::build) fn paired_vm_runtime_path(
    environment: &str,
    runtime_name: &str,
) -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os(environment) {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "{environment} points to missing runtime `{}`",
            path.display()
        ));
    }

    let current =
        std::env::current_exe().map_err(|err| format!("failed to resolve current terlc: {err}"))?;
    let mut candidates = Vec::new();
    if let Some(parent) = current.parent() {
        candidates.push(parent.join(runtime_name));
        if let Some(grandparent) = parent.parent() {
            candidates.push(grandparent.join(runtime_name));
        }
    }
    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(format!(
        "terlc build could not find paired `{runtime_name}` runtime; install the complete VM runtime or set {environment}"
    ))
}

/// Marks a launcher executable on Unix platforms.
#[cfg(unix)]
pub(in crate::commands::build) fn set_launcher_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)
        .map_err(|err| {
            format!(
                "failed to read launcher metadata `{}`: {err}",
                path.display()
            )
        })?
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).map_err(|err| {
        format!(
            "failed to mark launcher executable `{}`: {err}",
            path.display()
        )
    })
}

/// Marks a launcher executable on non-Unix platforms.
#[cfg(not(unix))]
pub(in crate::commands::build) fn set_launcher_executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Returns the conventional executable artifact stem for a package.
pub(in crate::commands::build) fn executable_vm_artifact_stem(
    manifest: &project_manifest::ProjectManifest,
) -> String {
    let mut module = source_package_path(&manifest.package);
    module.push("Main".to_string());
    module.join("_")
}

/// Returns the emitted package executable filename.
pub(in crate::commands::build) fn package_executable_name(package_name: &str) -> String {
    format!("{package_name}{}", std::env::consts::EXE_SUFFIX)
}

/// Prefers the package's Main only when that module exists. Libraries and
/// service-only packages may intentionally have no Main declaration.
pub(super) fn project_main_module(
    source_roots: &[source_roots::SourceRootBuildUnit],
) -> Option<String> {
    let root = source_roots.last()?;
    let package = root.package_path.as_ref()?;
    let source = package
        .iter()
        .fold(root.path.clone(), |path, part| path.join(part));
    source
        .join("Main.terl")
        .is_file()
        .then(|| format!("{}.Main", package.join(".")))
}
