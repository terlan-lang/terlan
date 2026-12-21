use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::validation::native_policy::NativePolicy;
use crate::validation::target_profile::{TargetProfile, TargetProfileCheckOptions};
use crate::CliState;

use super::arguments::{TestArgs, TEST_SOURCE_PATTERN_DESCRIPTION};
use super::execution::TestProjectContext;
use super::suite::{run_js_test_files, run_terlan_vm_test_files};

/// Validates all JavaScript test modules below one directory.
///
/// Inputs:
/// - `args`: parsed test arguments whose path is a directory.
/// - `state`: global CLI state used for formal compilation.
/// - `profile`: effective JavaScript target profile for every file.
///
/// Output:
/// - `ExitCode::SUCCESS` when every discovered JS test file validates.
/// - `ExitCode::from(1)` when discovery fails, no test files exist, manifest
///   flags are used with a directory, or any test file fails.
///
/// Transformation:
/// - Recursively discovers `*Test.terl` or legacy `*_test.terl` files in
///   deterministic order, then validates each owning project once and reuses
///   content-addressed validation evidence for unchanged modules.
pub(super) fn run_js_test_directory(
    args: &TestArgs,
    state: CliState,
    profile: TargetProfile,
) -> ExitCode {
    if args.emit_test_manifest.is_some() || args.emit_test_result_manifest.is_some() {
        eprintln!(
            "test manifest output is only supported for a single {TEST_SOURCE_PATTERN_DESCRIPTION} file"
        );
        return ExitCode::from(1);
    }

    let mut files = Vec::new();
    if let Err(message) = collect_test_files(Path::new(&args.path), &mut files) {
        eprintln!("{message}");
        return ExitCode::from(1);
    }
    files.sort();
    if files.is_empty() {
        eprintln!(
            "no {TEST_SOURCE_PATTERN_DESCRIPTION} files found in {}",
            args.path
        );
        return ExitCode::from(1);
    }

    run_js_test_files(args, state, profile, files, &[])
}

/// Executes all test modules below one directory through the Terlan VM.
///
/// Inputs:
/// - `args`: parsed test arguments whose path is a directory.
/// - `state`: global CLI state used for formal compilation and execution.
///
/// Output:
/// - `ExitCode::SUCCESS` when every discovered test file passes in the VM.
/// - `ExitCode::from(1)` when discovery fails, no test files exist, manifest
///   flags are used with a directory, or any file fails.
///
/// Transformation:
/// - Recursively discovers `*Test.terl` or legacy `*_test.terl` files in
///   deterministic order, then compiles their combined reachable closure as
///   one suite. Unfiltered coverage also compiles every package declaration.
pub(super) fn run_terlan_vm_test_directory(args: &TestArgs, state: CliState) -> ExitCode {
    if args.emit_test_manifest.is_some() || args.emit_test_result_manifest.is_some() {
        eprintln!(
            "test manifest output is only supported for a single {TEST_SOURCE_PATTERN_DESCRIPTION} file"
        );
        return ExitCode::from(1);
    }

    let mut files = Vec::new();
    if let Err(message) = collect_test_files(Path::new(&args.path), &mut files) {
        eprintln!("{message}");
        return ExitCode::from(1);
    }
    files.sort();
    if files.is_empty() {
        eprintln!(
            "no {TEST_SOURCE_PATTERN_DESCRIPTION} files found in {}",
            args.path
        );
        return ExitCode::from(1);
    }

    run_terlan_vm_test_files(
        args,
        state,
        files,
        args.requires_complete_project(true),
        &[],
    )
}

/// Prepares manifest source roots for one test file.
///
/// Inputs:
/// - `path`: active test file passed to `terlc test`.
/// - `state`: command state before project-specific cache selection.
/// - `profile`: profile used to validate project source roots.
/// - `exhaustive_project`: whether every project implementation must typecheck.
///
/// Output:
/// - Optional project context and state with an effective cache directory.
/// - Error text when a discovered project manifest or source root is invalid.
///
/// Transformation:
/// - Walks upward from the test file to find `terlan.toml`; when found, reads
///   `[build] source_roots`, prepares their interfaces, and uses the same cache
///   for subsequent test compilation. Directory runs also typecheck every
///   implementation; focused files defer implementation checks to their
///   reachable compilation closure.
pub(super) fn prepare_test_project_context(
    path: &str,
    state: CliState,
    profile: TargetProfile,
    exhaustive_project: bool,
) -> Result<(Option<TestProjectContext>, CliState), String> {
    prepare_test_project_context_with_support(path, &[], state, profile, exhaustive_project)
}

/// Prepares a test project while admitting explicitly supplied support roots.
pub(super) fn prepare_test_project_context_with_support(
    path: &str,
    support_paths: &[PathBuf],
    state: CliState,
    profile: TargetProfile,
    exhaustive_project: bool,
) -> Result<(Option<TestProjectContext>, CliState), String> {
    let Some(context) =
        discover_test_project_context_with_support(Path::new(path), support_paths, &state)?
    else {
        return Ok((None, state));
    };

    let project_state = prepare_project_roots(&context, state, profile, exhaustive_project)?;
    Ok((Some(context), project_state))
}

/// Configure the project cache and prepare all roots for an exhaustive run.
pub(super) fn prepare_project_roots(
    context: &TestProjectContext,
    mut project_state: CliState,
    profile: TargetProfile,
    exhaustive_project: bool,
) -> Result<CliState, String> {
    project_state.target_profile = profile;
    project_state.cache_dir = Some(context.cache_dir.clone());
    project_state.incremental = true;

    for root in &context.compilation_source_roots {
        if exhaustive_project {
            let status = crate::commands::check::run_check_resolved_root(
                root,
                &context.compilation_source_roots,
                project_state.clone(),
            );
            if status != ExitCode::SUCCESS {
                return Err(format!(
                    "project source root `{}` failed while preparing tests",
                    root.display()
                ));
            }
        } else if let Err(message) =
            crate::commands::build::prepare_source_root_interfaces(root, &project_state)
        {
            return Err(format!(
                "project source root `{}` failed interface preparation: {message}",
                root.display()
            ));
        }
    }

    Ok(project_state)
}

/// Discovers the nearest Terlan project containing a test file.
///
/// Inputs:
/// - `test_path`: source path passed to `terlc test`.
/// - `state`: caller cache and diagnostic options.
///
/// Output:
/// - Project context when an ancestor `terlan.toml` exists.
/// - `None` for standalone test files.
///
/// Transformation:
/// - Canonicalizes the test path, searches ancestors for the project manifest,
///   resolves manifest source roots against the project root.
pub(super) fn discover_test_project_context(
    test_path: &Path,
    state: &CliState,
) -> Result<Option<TestProjectContext>, String> {
    discover_test_project_context_with_support(test_path, &[], state)
}

/// Discovers a test project and adds source roots owning explicit support files.
pub(super) fn discover_test_project_context_with_support(
    test_path: &Path,
    support_paths: &[PathBuf],
    state: &CliState,
) -> Result<Option<TestProjectContext>, String> {
    let Some(root) = discover_test_project_root(test_path) else {
        return Ok(None);
    };

    let manifest_path = root.join("terlan.toml");
    let manifest = read_vm_test_project_manifest(&manifest_path)
        .map_err(|err| format!("failed to read test project manifest: {err}"))?;
    let cache_dir = state
        .cache_dir
        .clone()
        .unwrap_or_else(|| root.join(".terlan"));
    let dependencies = crate::commands::build::resolve_project_test_dependencies(&root, &manifest)
        .map_err(|error| format!("failed to resolve test project dependencies: {error}"))?;

    let mut compilation_source_roots = dependencies.source_roots;
    let test_source_root = infer_test_source_root(test_path, &root, state.diagnostic_format)?;
    let already_present = compilation_source_roots
        .iter()
        .any(|candidate| candidate == &test_source_root);
    let contains_configured_root = compilation_source_roots
        .iter()
        .any(|candidate| candidate.starts_with(&test_source_root));
    if !already_present && !contains_configured_root {
        compilation_source_roots.push(test_source_root);
    }
    for support_path in support_paths {
        let support_project = discover_test_project_root(support_path).ok_or_else(|| {
            format!(
                "test support source `{}` is not inside a Terlan project",
                support_path.display()
            )
        })?;
        if support_project != root {
            return Err(format!(
                "test support source `{}` belongs to project `{}`, expected `{}`",
                support_path.display(),
                support_project.display(),
                root.display()
            ));
        }
        let support_root = infer_test_source_root(support_path, &root, state.diagnostic_format)?;
        let already_present = compilation_source_roots
            .iter()
            .any(|candidate| candidate == &support_root);
        let contains_configured_root = compilation_source_roots
            .iter()
            .any(|candidate| candidate.starts_with(&support_root));
        if !already_present && !contains_configured_root {
            compilation_source_roots.push(support_root);
        }
    }

    let coverage_source_roots = manifest
        .source_roots
        .iter()
        .map(|source_root| root.join(source_root))
        .collect();
    Ok(Some(TestProjectContext {
        project_root: root,
        cache_dir,
        compilation_source_roots,
        coverage_source_roots,
        native_helper_candidates: dependencies.native_helper_candidates,
    }))
}

/// Infers the source root that owns one active test module.
///
/// The root participates in compilation closure discovery only. Test suffix
/// discovery still decides which modules execute, while coverage remains
/// limited to the package's declared production roots.
fn infer_test_source_root(
    test_path: &Path,
    project_root: &Path,
    format: crate::DiagnosticFormat,
) -> Result<PathBuf, String> {
    let canonical = test_path.canonicalize().map_err(|error| {
        format!(
            "cannot resolve test source `{}`: {error}",
            test_path.display()
        )
    })?;
    let source = fs::read_to_string(&canonical)
        .map_err(|error| format!("cannot read test source `{}`: {error}", canonical.display()))?;
    let syntax = crate::formal_pipeline::parse_source_as_syntax_output(
        &canonical.to_string_lossy(),
        &source,
    )
    .map_err(|error| {
        crate::formal_pipeline::render_source_parse_error(
            &canonical.to_string_lossy(),
            &error,
            format,
        )
    })?;
    let mut source_root = canonical
        .parent()
        .ok_or_else(|| format!("test source `{}` has no parent", canonical.display()))?;
    for _ in 1..syntax.module_name.split('.').count() {
        source_root = source_root.parent().ok_or_else(|| {
            format!(
                "test source `{}` is too shallow for module `{}`",
                canonical.display(),
                syntax.module_name
            )
        })?;
    }
    let source_root = source_root.to_path_buf();
    crate::commands::source_layout::validate_module_layout(
        &source_root,
        &canonical,
        &syntax.module_name,
    )?;
    if !source_root.starts_with(project_root) {
        return Err(format!(
            "test source root `{}` escapes project `{}`",
            source_root.display(),
            project_root.display()
        ));
    }
    Ok(source_root)
}

/// Resolves only native helpers whose provider modules survived test closure pruning.
pub(super) fn reachable_native_helper_environment(
    context: Option<&TestProjectContext>,
    sources: &[crate::commands::build::vm_artifact::native_debug::NativeDebugInput],
    timings: bool,
) -> Result<Vec<(String, PathBuf)>, String> {
    let Some(context) = context else {
        return Ok(Vec::new());
    };
    let files = sources
        .iter()
        .map(|source| source.source_path())
        .collect::<Vec<_>>();
    let mut environment = crate::commands::build::build_reachable_test_native_helpers(
        &context.native_helper_candidates,
        &files,
        timings,
    )?;
    environment.sort_by(|left, right| left.0.cmp(&right.0));
    environment.dedup_by(|left, right| left.0 == right.0 && left.1 == right.1);
    Ok(environment)
}

/// Finds the nearest owning project without resolving or building dependencies.
pub(super) fn discover_test_project_root(test_path: &Path) -> Option<PathBuf> {
    let canonical_test = fs::canonicalize(test_path).ok()?;
    let mut current = canonical_test.parent();
    while let Some(dir) = current {
        if dir.join("terlan.toml").is_file() {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }
    None
}

/// Reads project metadata for VM-owned test execution.
///
/// Inputs:
/// - `manifest_path`: path to the owning `terlan.toml`.
///
/// Output:
/// - Parsed project manifest for test source-root discovery.
/// - Error text from the normal project-manifest parser when the manifest is
///   invalid for test execution.
///
/// Transformation:
/// - Uses the normal parser and does not apply any legacy compatibility fallback.
pub(super) fn read_vm_test_project_manifest(
    manifest_path: &Path,
) -> Result<crate::commands::build::project_manifest::ProjectManifest, String> {
    crate::commands::build::project_manifest::read_project_manifest(manifest_path)
}

/// Collects test source files below a directory.
///
/// Inputs:
/// - `dir`: directory to traverse.
/// - `files`: accumulator for discovered test files.
///
/// Output:
/// - `Ok(())` when traversal succeeds.
/// - `Err(message)` when the directory cannot be read.
///
/// Transformation:
/// - Recursively walks the directory tree and records only files accepted by
///   the `*Test.terl` or legacy `*_test.terl` source layout predicate.
pub(super) fn collect_test_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(dir)
        .map_err(|err| format!("failed to read test directory {}: {err}", dir.display()))?
    {
        let entry = entry.map_err(|err| {
            format!(
                "failed to read test directory entry in {}: {err}",
                dir.display()
            )
        })?;
        let path = entry.path();
        if path.is_dir() {
            collect_test_files(&path, files)?;
        } else if path.to_str().is_some_and(is_test_source_path) {
            files.push(path);
        }
    }
    Ok(())
}

/// Recognize both test suffixes while keeping the assertion library itself
/// out of discovery. Standalone Test.terl files remain valid in projects.
pub(super) fn is_test_source_path(path: &str) -> bool {
    let path = Path::new(path);
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if name == "Test.terl"
        && path.canonicalize().is_ok_and(|file| {
            file.ends_with("std/test/Test.terl")
                && file
                    .ancestors()
                    .nth(2)
                    .is_some_and(|root| root.join("manifest.toml").is_file())
        })
    {
        return false;
    }
    name.ends_with("Test.terl") || name.ends_with("_test.terl")
}

/// Builds target-profile options for test compilation paths.
///
/// Inputs:
/// - `state`: CLI state carrying native policy.
/// - `allow_asset_imports`: whether the test path owns asset import resolution.
///
/// Output:
/// - Target-profile validation options for primary and support test modules.
///
/// Transformation:
/// - Keeps test validation aligned with package build: NativeBoundary-backed std
///   APIs are admitted only when native policy is not pure.
pub(super) fn test_target_profile_options(
    state: &CliState,
    allow_asset_imports: bool,
) -> TargetProfileCheckOptions {
    TargetProfileCheckOptions {
        allow_asset_imports,
        allow_rust_backed_std_modules: state.native_policy != NativePolicy::Pure,
    }
}
