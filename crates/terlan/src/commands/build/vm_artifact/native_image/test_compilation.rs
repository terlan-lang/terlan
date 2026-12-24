//! Test images retain the provider selection for their precise executable roots.
use super::*;

pub(crate) struct CompiledTestImage {
    pub(crate) path: Option<PathBuf>,
    pub(crate) sources: Vec<PathBuf>,
}

/// Keep declaration coverage images separate from ordinary test and build caches.
pub(crate) struct TestImageOptions {
    pub(crate) timing: crate::compiler_timings::test::TestTiming,
    pub(crate) incremental: bool,
    pub(crate) declaration_coverage: bool,
    pub(crate) instrument_assertions: bool,
}

/// Compiles a test image by moving its complete CoreIR closure into lowering.
pub(crate) fn compile_test_native_image_owned(
    workspace: &Path,
    native_cache_root: &Path,
    module_stem: &str,
    mut cores: Vec<CoreModule>,
    roots: Vec<(String, String, usize)>,
    debug_inputs: &[NativeDebugInput],
    options: TestImageOptions,
) -> Result<CompiledTestImage, terlan_runtime_abi::BoundaryError> {
    let diagnostic = |message| {
        terlan_runtime_abi::BoundaryError::message(
            terlan_runtime_abi::ErrorDomain::NativeImageAdmission,
            "compile test image",
            message,
        )
    };
    // Root the actual assertion adapters before pruning. Using the original
    // names here can silently drop a failed assertion in a sequence.
    let roots = if options.instrument_assertions {
        options
            .timing
            .measure("instrumentation", || {
                crate::compiler::native_ir::instrument_test_assertions(&mut cores, &roots)
            })
            .map_err(|error| diagnostic(error.to_string()))?
    } else {
        roots
    };
    let vm_dir = workspace.join("vm");
    fs::create_dir_all(&vm_dir)
        .map_err(|error| diagnostic(format!("cannot create test AOT output directory: {error}")))?;
    compile_owned_rooted_native_application_image(
        &vm_dir,
        native_cache_root,
        module_stem,
        cores,
        RootedNativeApplicationInput {
            roots: &roots,
            debug_inputs,
            policy: if options.declaration_coverage {
                NativeCodegenPolicy::DeclarationCoverage
            } else {
                NativeCodegenPolicy::Development
            },
            incremental: options.incremental,
        },
    )
    .map(|image| {
        let sources = executable_sources(image.as_ref(), debug_inputs);
        CompiledTestImage {
            path: image.map(|image| image.cached_image_path),
            sources,
        }
    })
    .map_err(|error| diagnostic(build_error_message(error)))
}
