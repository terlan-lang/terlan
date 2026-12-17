use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::arguments::{parse_test_args, TestArgs, TestTarget, TEST_SOURCE_PATTERN_DESCRIPTION};
use super::coverage::DeclarationCoverage;
use super::discovery::{discover_tests, select_tests, TestKind};
use super::manifest::{
    print_validation_report, validation_report, write_test_manifest, write_test_result_manifest,
    TestRunReport, TestRunStatus,
};
use super::project_closure::{
    compile_project_source_core_closure, prepare_project_source_interface_closure,
};
use super::project_context::{
    discover_test_project_context, is_test_source_path, prepare_test_project_context,
    reachable_native_helper_environment, run_js_test_directory, run_terlan_vm_test_directory,
    test_target_profile_options,
};
use super::style::TestOutputStyle;
use super::vm_runner::run_discovered_terlan_vm_tests;
use super::wasm::run_wasm_tests;
use crate::commands::build::vm_artifact::native_debug::NativeDebugInput;
use crate::commands::build::vm_artifact::native_image::{
    compile_test_native_image_owned, TestImageOptions,
};
use crate::commands::dev_dependencies;
use crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic;
use crate::terlan_typeck::{CoreImportKind, CoreModule};
use crate::validation::target_profile::TargetProfile;
use crate::{CliCommand, CliState};

/// Project context discovered for an editor-launched test file.
///
/// Inputs:
/// - Produced from a test source path below a directory containing
///   `terlan.toml`.
///
/// Output:
/// - Resolved cache directory, source roots, and native artifact bindings.
///
/// Transformation:
/// - Keeps enough project metadata for `terlc test <file>` to behave like a
///   package-local test run, including target runtimes selected by package
///   resolution, instead of compiling the active test file in isolation.
#[derive(Debug, Clone)]
pub(super) struct TestProjectContext {
    pub(super) project_root: PathBuf,
    pub(super) cache_dir: PathBuf,
    /// Root package plus dependency sources required for compilation.
    pub(super) compilation_source_roots: Vec<PathBuf>,
    /// Root package sources owned by this package's coverage report.
    pub(super) coverage_source_roots: Vec<PathBuf>,
    pub(super) native_helper_environment: Vec<(String, PathBuf)>,
    pub(super) native_helper_candidates: Vec<crate::commands::build::TestNativeHelperCandidate>,
}

/// Checked module plus the source metadata needed by native coverage records.
pub(super) struct TestCompiledModule {
    pub(super) core: CoreModule,
    pub(super) native_debug: NativeDebugInput,
}

/// Executes the `test` CLI command.
///
/// Inputs:
/// - `cmd`: parsed CLI command containing a source path plus command-local
///   target flags.
/// - `state`: parsed global CLI state including diagnostic format, cache
///   directory, native policy, and target profile.
///
/// Output:
/// - `ExitCode::SUCCESS` when every discovered test passes on the target.
/// - `ExitCode::from(2)` for malformed command arguments.
/// - `ExitCode::from(1)` for compile, discovery, emit, backend compile, or
///   test execution failures.
///
/// Transformation:
/// - Routes each explicit source module or directory through the formal
///   compiler path, discovers `@test` declarations, and executes them against
///   the selected test target without starting another compiler process.
pub(crate) fn run(cmd: CliCommand, state: CliState) -> ExitCode {
    let args = match parse_test_args(&cmd.args) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            crate::print_usage();
            return ExitCode::from(2);
        }
    };

    let paths = std::iter::once(args.path.clone())
        .chain(args.additional_paths.iter().cloned())
        .collect::<Vec<_>>();
    if paths.len() > 1 {
        return super::batch::run_path_batch(&args, state, &paths);
    }
    let mut failed = false;
    for path in paths {
        let mut path_args = args.clone();
        path_args.path = path;
        path_args.additional_paths.clear();
        if run_path(&path_args, state.clone()) != ExitCode::SUCCESS {
            failed = true;
        }
    }
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

pub(super) fn run_path(args: &TestArgs, state: CliState) -> ExitCode {
    let dependency_session =
        match dev_dependencies::start_project_dependencies_for_path(Path::new(&args.path)) {
            Ok(session) => Some(session),
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
        };

    let outcome = match args.target {
        TestTarget::TerlanVm => run_terlan_vm_tests(args, state),
        TestTarget::Js => run_js_tests(args, state),
        TestTarget::Wasm => run_wasm_tests(args, state),
    };
    dev_dependencies::finish_dependency_session(dependency_session, outcome)
}

/// Validates discovered tests through the JavaScript target compile path.
///
/// Inputs:
/// - `args`: parsed test arguments, including one source file or directory and
///   optional manifest output paths.
/// - `state`: global CLI state used for diagnostics, cache, native policy, and
///   target-profile selection.
///
/// Output:
/// - `ExitCode::from(1)` for incomplete execution even if compilation succeeds.
/// - Explicit not-executed result entries for successfully validated tests.
/// - Diagnostics when profile selection, discovery, compilation, or manifest
///   writing fails before a validation report can be produced.
///
/// Transformation:
/// - Compiles each test module through the formal pipeline with a JavaScript
///   target profile, validates source-level test declarations, and records a
///   non-execution report without claiming JavaScript runtime test passes.
pub(super) fn run_js_tests(args: &TestArgs, state: CliState) -> ExitCode {
    let profile = match effective_js_test_profile(state.target_profile) {
        Ok(profile) => profile,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };

    let path = args.path.as_str();
    if Path::new(path).is_dir() {
        return run_js_test_directory(args, state, profile);
    }
    if !is_test_source_path(path) {
        eprintln!(
            "terlc test requires a {TEST_SOURCE_PATTERN_DESCRIPTION} source file for JS validation: {path}"
        );
        return ExitCode::from(1);
    }

    let (_, state) = match prepare_test_project_context(path, state, profile, false) {
        Ok(result) => result,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };

    let source = match crate::support::read_file(path) {
        Ok(source) => source,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    let compiled =
        match crate::formal_pipeline::compile_syntax_module_through_phases_with_profile_options(
            path,
            &source,
            state.diagnostic_format,
            state.cache_dir.as_deref(),
            state.native_policy,
            profile,
            test_target_profile_options(&state, true),
        ) {
            Ok(compiled) => compiled,
            Err(exit_code) => return exit_code,
        };

    let tests = match discover_tests(&compiled.syntax_output) {
        Ok(tests) => tests,
        Err(messages) => {
            for message in messages {
                eprintln!("{message}");
            }
            return ExitCode::from(1);
        }
    };
    let kind = if args.benchmark {
        TestKind::Benchmark
    } else {
        TestKind::Test
    };
    let tests = match select_tests(tests, &args.test_names, path, kind) {
        Ok(tests) => tests,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    if let Some(manifest_path) = args.emit_test_manifest.as_deref() {
        if let Err(message) = write_test_manifest(
            manifest_path,
            path,
            &compiled.syntax_output.module_name,
            "js",
            profile.as_str(),
            &tests,
        ) {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    }
    if tests.is_empty() {
        eprintln!("no {} declarations found in {path}", kind.annotation());
        return ExitCode::from(1);
    }

    let report = validation_report(&tests);
    if let Some(result_manifest_path) = args.emit_test_result_manifest.as_deref() {
        if let Err(message) = write_test_result_manifest(
            result_manifest_path,
            path,
            &compiled.syntax_output.module_name,
            "js",
            profile.as_str(),
            &report,
            None,
        ) {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    }
    let output_style = TestOutputStyle::from_diagnostic_format(state.diagnostic_format);
    print_validation_report(&report, output_style);
    eprintln!("error[test.js.execution_unavailable]: JavaScript test declarations compiled but were not executed; compilation is not a passing test run");
    ExitCode::from(1)
}

/// Executes discovered tests through the compiler-owned Terlan VM.
///
/// Inputs:
/// - `args`: parsed test arguments, including one source file or directory and
///   optional manifest output paths.
/// - `state`: global CLI state used for diagnostics, cache, native policy, and
///   target-profile checks.
///
/// Output:
/// - `ExitCode::SUCCESS` when every selected test returns `true`.
/// - `ExitCode::from(1)` when compilation, discovery, VM loading, VM
///   execution, or manifest writing fails.
///
/// Transformation:
/// - Compiles each test module to a native `.tvm` image. Every selected test
///   must be a native export; runtime CoreIR interpretation is forbidden.
pub(super) fn run_terlan_vm_tests(args: &TestArgs, state: CliState) -> ExitCode {
    let path = args.path.as_str();
    if Path::new(path).is_dir() {
        return run_terlan_vm_test_directory(args, state);
    }
    let mut coverage = args.coverage.then(DeclarationCoverage::default);
    let status = run_terlan_vm_test_file(args, state, coverage.as_mut());
    finish_declaration_coverage(
        status,
        args.coverage_threshold,
        coverage,
        &args.coverage_sources,
    )
}

/// Executes one Terlan VM test file and optionally contributes native coverage.
pub(super) fn run_terlan_vm_test_file(
    args: &TestArgs,
    state: CliState,
    coverage: Option<&mut DeclarationCoverage>,
) -> ExitCode {
    let path = args.path.as_str();
    if !is_test_source_path(path) {
        eprintln!(
            "terlc test requires a {TEST_SOURCE_PATTERN_DESCRIPTION} source file for Terlan VM execution: {path}"
        );
        return ExitCode::from(1);
    }

    // A focused file owns only its import closure. Publish source signatures so
    // imports resolve, then let closure compilation typecheck reachable modules.
    let mut project_context = match discover_test_project_context(Path::new(path), &state) {
        Ok(context) => context,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    let mut state = state;
    state.target_profile = TargetProfile::Vm;
    state.incremental = true;
    let source = match crate::support::read_file(path) {
        Ok(source) => source,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    if let Some(context) = project_context.as_mut() {
        context.cache_dir = super::project_closure::focused_cache_dir(context);
        state.cache_dir = Some(context.cache_dir.clone());
        // An implementation can outlive its retired interface. Recheck a
        // restored test against the project's current declarations.
        state.incremental =
            match prepare_project_source_interface_closure(context, &state, path, &source) {
                Ok(current) => current,
                Err(message) => {
                    eprintln!("{message}");
                    return ExitCode::from(1);
                }
            };
    }
    let mut summaries = crate::formal_pipeline::LinkInterfaces::project_roots();
    let compiled = match crate::commands::build::vm_artifact::compile_checked_vm_artifacts(
        path,
        &source,
        &state,
        test_target_profile_options(&state, true),
        &mut summaries,
    ) {
        Ok(compiled) => compiled,
        Err(exit_code) => return exit_code,
    };

    // Dependency compilation still performs its own incremental checks.
    state.incremental = true;
    let tests = match discover_tests(&compiled.syntax_output) {
        Ok(tests) => tests,
        Err(messages) => {
            for message in messages {
                eprintln!("{message}");
            }
            return ExitCode::from(1);
        }
    };
    let kind = if args.benchmark {
        TestKind::Benchmark
    } else {
        TestKind::Test
    };
    let tests = match select_tests(tests, &args.test_names, path, kind) {
        Ok(tests) => tests,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    if let Some(manifest_path) = args.emit_test_manifest.as_deref() {
        if let Err(message) = write_test_manifest(
            manifest_path,
            path,
            &compiled.syntax_output.module_name,
            "terlan-vm",
            TargetProfile::Vm.as_str(),
            &tests,
        ) {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    }
    if tests.is_empty() {
        eprintln!("no {} declarations found in {path}", kind.annotation());
        return ExitCode::from(1);
    }

    let project_core_modules = match project_context.as_ref() {
        Some(context) => {
            match compile_project_source_core_closure(
                context,
                &state,
                &[PathBuf::from(path)],
                &[&compiled.core],
                summaries,
            ) {
                Ok(modules) => modules,
                Err(exit_code) => return exit_code,
            }
        }
        None => Vec::new(),
    };
    let std_import_roots = std::iter::once(&compiled.core)
        .chain(project_core_modules.iter().map(|module| &module.core))
        .collect::<Vec<_>>();
    let imported_std_core_modules = match compile_imported_std_source_core_modules(
        &std_import_roots,
        &[PathBuf::from(path)],
        &state,
    ) {
        Ok(modules) => modules,
        Err(exit_code) => return exit_code,
    };
    let module_name = compiled.syntax_output.module_name.clone();
    let test_roots = tests
        .iter()
        .map(|test| (module_name.clone(), test.name.clone(), 0))
        .collect::<Vec<_>>();
    let active_debug_input = NativeDebugInput::capture_owned(
        path.to_string(),
        source,
        &compiled.core,
        &compiled.syntax_output,
    );
    let mut application_cores = vec![compiled.core];
    let mut debug_inputs = vec![active_debug_input];
    for module in project_core_modules
        .into_iter()
        .chain(imported_std_core_modules)
    {
        application_cores.push(module.core);
        debug_inputs.push(module.native_debug);
    }
    let native_helper_environment = match reachable_native_helper_environment(
        project_context.as_ref(),
        &application_cores,
        state.timings,
    ) {
        Ok(environment) => environment,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    super::planning_facts::emit(
        state.timings,
        &application_cores,
        &native_helper_environment,
    );

    let module_stem = module_name.replace('.', "_");
    let test_aot_workspace = state.out_dir.join("test-aot").join(&module_stem);
    let native_cache_root = state
        .cache_dir
        .clone()
        .unwrap_or_else(|| state.out_dir.join(".terlan"))
        .join("native-aot");
    let native_image = match super::planning_facts::timed(state.timings, "native-image", || {
        let test_roots = if args.benchmark {
            Ok(test_roots)
        } else {
            crate::compiler::native_ir::instrument_test_assertions(
                &mut application_cores,
                &test_roots,
            )
            .map_err(|error| error.to_string())
        }?;
        compile_test_native_image_owned(
            &test_aot_workspace,
            &native_cache_root,
            &module_stem,
            application_cores,
            &test_roots,
            &debug_inputs,
            TestImageOptions {
                incremental: state.incremental,
                explicit_coverage: !args.coverage_sources.is_empty(),
            },
        )
    }) {
        Ok(image) => image,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };

    if args.no_run {
        println!(
            "compiled {} {} in {path}; execution skipped",
            tests.len(),
            if tests.len() == 1 { "test" } else { "tests" }
        );
        return ExitCode::SUCCESS;
    }

    let report = match super::planning_facts::timed(state.timings, "execution", || {
        run_discovered_terlan_vm_tests(
            module_name.as_str(),
            &tests,
            native_image.as_deref(),
            &native_helper_environment,
            if args.benchmark {
                Some((args.benchmark_warmup, args.benchmark_samples))
            } else {
                None
            },
            args.emit_test_result_manifest.is_some(),
        )
    }) {
        Ok(report) => report,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    if let Some(coverage) = coverage {
        let Some(native_image) = native_image.as_deref() else {
            eprintln!("error[test.coverage.image]: VM tests did not produce a native image");
            return ExitCode::from(1);
        };
        let standalone_root = [PathBuf::from(path)];
        let coverage_source_roots = if args.coverage_sources.is_empty() {
            project_context
                .as_ref()
                .map_or(standalone_root.as_slice(), |context| {
                    context.coverage_source_roots.as_slice()
                })
        } else {
            args.coverage_sources.as_slice()
        };
        if let Err(message) = super::planning_facts::timed(state.timings, "coverage", || {
            coverage.record_image(
                native_image,
                coverage_source_roots,
                &report.covered_callables,
            )
        }) {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    }
    if let Some(result_manifest_path) = args.emit_test_result_manifest.as_deref() {
        if let Err(message) = write_test_result_manifest(
            result_manifest_path,
            path,
            &module_name,
            "terlan-vm",
            TargetProfile::Vm.as_str(),
            &report,
            native_image.as_deref(),
        ) {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    }
    let output_style = TestOutputStyle::from_diagnostic_format(state.diagnostic_format);
    if args.benchmark {
        print_benchmark_report(&report, output_style);
    } else {
        print_runtime_test_report(&report, output_style);
    }
    if report.is_success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Applies one command-level declaration coverage threshold after test execution.
pub(super) fn finish_declaration_coverage(
    status: ExitCode,
    threshold: Option<u8>,
    coverage: Option<DeclarationCoverage>,
    explicit_sources: &[PathBuf],
) -> ExitCode {
    if status != ExitCode::SUCCESS {
        return status;
    }
    let Some(mut coverage) = coverage else {
        return status;
    };
    if let Err(message) = coverage.include_explicit_sources(explicit_sources) {
        eprintln!("{message}");
        return ExitCode::FAILURE;
    }
    match coverage.finish(threshold, !explicit_sources.is_empty()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!(
                "error[test.coverage.threshold]: Terlan declaration coverage is below {}%",
                threshold.unwrap_or_default()
            );
            ExitCode::from(1)
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}

/// Compiles imported standard-library sources needed by standalone std tests.
///
/// Inputs:
/// - `test_core`: active test module with resolved CoreIR imports.
/// - `test_paths`: active test source paths.
/// - `state`: VM test command state with cache and native policy.
///
/// Output:
/// - Checked CoreIR modules for imported std sources that exist beside the
///   repository std tree.
///
/// Transformation:
/// - Maps runtime module imports such as `std.range.Range` to
///   `std/range/Range.terl`, skips intrinsic-only std modules that have no
///   source file in the current checkout, and compiles found sources for VM
///   execution before test dispatch.
pub(super) fn compile_imported_std_source_core_modules(
    root_cores: &[&CoreModule],
    test_paths: &[PathBuf],
    state: &CliState,
) -> Result<Vec<TestCompiledModule>, ExitCode> {
    let mut modules = Vec::new();
    let mut seen = BTreeSet::new();
    // Type-only imports own runtime layout identities even when no function
    // from the provider is called (for example Task.result's Error payload).
    let mut pending = root_cores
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
    let active_files = test_paths
        .iter()
        .filter_map(|path| fs::canonicalize(path).ok())
        .collect::<BTreeSet<_>>();
    let test_path = test_paths
        .first()
        .map(PathBuf::as_path)
        .unwrap_or(Path::new("."));
    let mut summaries = crate::formal_pipeline::LinkInterfaces::default();
    while let Some(module) = pending.pop_front() {
        let Some(path) = imported_std_source_path(&module, test_path) else {
            continue;
        };
        if fs::canonicalize(&path)
            .ok()
            .is_some_and(|candidate| active_files.contains(&candidate))
        {
            continue;
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        let path_text = path.to_string_lossy().into_owned();
        let source = match crate::support::read_file(&path_text) {
            Ok(source) => source,
            Err(message) => {
                eprintln!("{message}");
                return Err(ExitCode::from(1));
            }
        };
        let compiled =
            crate::commands::build::vm_artifact::compile_checked_vm_artifacts_with_interfaces(
                &path_text,
                &source,
                state,
                test_target_profile_options(state, true),
                crate::formal_pipeline::InterfaceInputs::linked(
                    state.cache_dir.as_deref(),
                    &mut summaries,
                ),
            )?;
        let mut core = compiled.core;
        pending.extend(
            core.imports
                .iter()
                .filter(|import| {
                    matches!(
                        import.kind,
                        CoreImportKind::Module | CoreImportKind::TypeModule
                    )
                })
                .map(|import| import.module.clone()),
        );
        remove_compiler_intrinsic_functions(&mut core);
        // Keep provider declarations even when all executable intrinsics are erased.
        let native_debug =
            NativeDebugInput::capture_owned(path_text, source, &core, &compiled.syntax_output);
        modules.push(TestCompiledModule { core, native_debug });
    }
    Ok(modules)
}

/// Removes compiler-owned intrinsic declarations from an imported std module.
///
/// Inputs:
/// - `module`: mutable checked standard-library CoreIR module.
///
/// Output:
/// - No return value; functions registered as compiler-owned primitive
///   intrinsics are removed in place.
///
/// Transformation:
/// - Uses the canonical module/name/arity intrinsic registry so placeholder
///   declaration bodies cannot shadow VM intrinsic evaluation when `terlc
///   test` merges executable std helpers into a standalone test module.
pub(super) fn remove_compiler_intrinsic_functions(module: &mut CoreModule) {
    let module_name = module.module.clone();
    module.functions.retain(|function| {
        core_primitive_intrinsic(&module_name, &function.name, function.arity).is_none()
    });
}

/// Resolves one imported std module to a source file in the current checkout.
///
/// Inputs:
/// - `module`: fully qualified std module name from CoreIR imports.
/// - `test_path`: active test path used to locate the repository std root.
///
/// Output:
/// - Source path when the module has a checked-in `.terl` implementation.
///
/// Transformation:
/// - Converts dots to path separators and tries the std root containing the
///   active test first, then the process working directory for installed
///   compiler development workflows.
pub(super) fn imported_std_source_path(module: &str, test_path: &Path) -> Option<PathBuf> {
    if !module.starts_with("std.") {
        return None;
    }
    let relative = PathBuf::from(format!("{}.terl", module.replace('.', "/")));
    let mut candidates = Vec::new();
    if let Some(root) = repository_root_from_std_path(test_path) {
        candidates.push(root.join(&relative));
    }
    if let Ok(current_dir) = std::env::current_dir() {
        candidates.push(current_dir.join(&relative));
    }
    if let Some(share_root) = crate::commands::release_layout::installed_share_root() {
        candidates.push(share_root.join(&relative));
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(&relative),
    );
    candidates.into_iter().find(|candidate| candidate.is_file())
}

/// Finds the repository root when a test lives below a `std` directory.
///
/// Inputs:
/// - `path`: test file path.
///
/// Output:
/// - Parent of the nearest `std` directory, if present.
///
/// Transformation:
/// - Walks path ancestors without touching the filesystem so relative test
///   paths and canonical paths both map to the same std tree shape.
fn repository_root_from_std_path(path: &Path) -> Option<PathBuf> {
    let mut current = path.parent();
    while let Some(dir) = current {
        if dir.file_name().and_then(|name| name.to_str()) == Some("std") {
            return dir.parent().map(Path::to_path_buf);
        }
        current = dir.parent();
    }
    None
}

/// Prints a runtime execution test report.
///
/// Inputs:
/// - `report`: completed runtime test report.
/// - `style`: terminal color policy for pass/fail labels.
///
/// Output:
/// - Human-readable test status lines written to stdout.
///
/// Transformation:
/// - Renders the same compact pass/fail shape as the VM runner without
///   exposing backend-specific crash details.
pub(super) fn print_runtime_test_report(report: &TestRunReport, style: TestOutputStyle) {
    println!("running {} tests", report.results.len());
    for result in &report.results {
        match result.status {
            TestRunStatus::Passed => {
                println!("test {} ... {}", result.name, style.success("ok"));
            }
            TestRunStatus::Failed => {
                println!("test {} ... {}", result.name, style.failure("FAILED"));
                if let Some(message) = result.message.as_deref() {
                    println!("  {message}");
                }
            }
            TestRunStatus::NotExecuted => {
                println!("test {} ... {}", result.name, style.failure("NOT EXECUTED"));
            }
        }
    }
    if report.is_success() {
        println!(
            "test result: {}. {} passed; 0 failed",
            style.success("ok"),
            report.passed
        );
    } else {
        println!(
            "test result: {}. {} passed; {} failed",
            style.failure("FAILED"),
            report.passed,
            report.failed
        );
    }
}

/// Prints native benchmark samples with stable min/median/p95 timing fields.
pub(super) fn print_benchmark_report(report: &TestRunReport, style: TestOutputStyle) {
    println!("running {} benchmarks", report.results.len());
    for result in &report.results {
        match result.status {
            TestRunStatus::Passed => println!(
                "benchmark {} ... {} ({} samples; min {} ns; median {} ns; p95 {} ns)",
                result.name,
                style.success("ok"),
                result.benchmark_samples.unwrap_or(0),
                result.benchmark_min_nanoseconds.unwrap_or(0),
                result.execution_nanoseconds,
                result.benchmark_p95_nanoseconds.unwrap_or(0),
            ),
            TestRunStatus::Failed => {
                println!("benchmark {} ... {}", result.name, style.failure("FAILED"));
                if let Some(message) = result.message.as_deref() {
                    println!("  {message}");
                }
            }
            TestRunStatus::NotExecuted => {
                println!(
                    "benchmark {} ... {}",
                    result.name,
                    style.failure("NOT EXECUTED")
                );
            }
        }
    }
    if report.is_success() {
        println!(
            "benchmark result: {}. {} passed; 0 failed",
            style.success("ok"),
            report.passed
        );
    } else {
        println!(
            "benchmark result: {}. {} passed; {} failed",
            style.failure("FAILED"),
            report.passed,
            report.failed
        );
    }
}

/// Returns the JavaScript profile used by `terlc test --target js`.
///
/// Inputs:
/// - `profile`: global target profile selected before command dispatch.
///
/// Output:
/// - `Ok(TargetProfile)` for accepted JS profiles.
/// - `Err(message)` when the selected profile is not compatible with JS tests.
///
/// Transformation:
/// - Treats the default global CoreV0 profile as an ergonomic request for
///   `js.shared`, while preserving explicit JS profile choices and rejecting
///   unrelated backend profiles.
pub(super) fn effective_js_test_profile(profile: TargetProfile) -> Result<TargetProfile, String> {
    if profile == TargetProfile::CoreV0 {
        return Ok(TargetProfile::JsShared);
    }
    if profile.is_js() {
        return Ok(profile);
    }
    Err(format!(
        "terlc test --target js requires --target-profile js.shared, js.browser, or js.worker; got {}",
        profile.as_str()
    ))
}
