//! Executable-root selection and checked CoreIR reuse.

use super::*;

impl NativeApplicationCores<'_> {
    /// Root pruning retains type declarations even in modules with no live
    /// code. Capture executable owners before specialization or inlining can
    /// move an operation into a caller from a different package.
    pub(super) fn executable_modules(&self) -> BTreeSet<String> {
        fn owners<'a>(cores: impl Iterator<Item = &'a CoreModule>) -> BTreeSet<String> {
            cores
                .filter(|core| !core.functions.is_empty())
                .map(|core| core.module.clone())
                .collect()
        }
        match self {
            Self::Borrowed(cores) => owners(cores.iter().copied()),
            Self::Owned(cores) => owners(cores.iter()),
        }
    }
}

/// Map module identities back to this build's source paths. Reused images
/// carry names only, never paths to helpers from another workspace.
pub(in crate::commands::build::vm_artifact) fn executable_sources(
    image: Option<&CompiledNativeApplicationImage>,
    sources: &[NativeDebugInput],
) -> Vec<PathBuf> {
    sources
        .iter()
        .filter(|source| {
            image.is_none_or(|image| image.executable_modules.contains(source.module_name()))
        })
        .map(|source| source.source_path().to_path_buf())
        .collect()
}

/// Compiles all supported CoreIR modules into one cached application image.
pub(in crate::commands::build::vm_artifact) fn compile_native_application_image(
    vm_dir: &Path,
    native_cache_root: &Path,
    image_stem: &str,
    mut cores: NativeApplicationCores<'_>,
    debug_inputs: &[NativeDebugInput],
    policy: NativeCodegenPolicy,
    incremental: bool,
) -> Result<Option<CompiledNativeApplicationImage>, BuildOneError> {
    let sites = match &mut cores {
        NativeApplicationCores::Owned(modules) => Some(OperationSites::extract(modules)),
        NativeApplicationCores::Borrowed(_) => None,
    };
    compile_native_application_image_with_identity(NativeApplicationCompileRequest {
        vm_dir,
        native_cache_root,
        image_stem,
        cores,
        debug_inputs,
        policy,
        incremental,
        application_identity: None,
        ir: None,
        sites,
    })
}

/// Compiles one application image from explicit executable roots.
pub(in crate::commands::build::vm_artifact) fn compile_rooted_native_application_image(
    vm_dir: &Path,
    native_cache_root: &Path,
    image_stem: &str,
    cores: &[&CoreModule],
    input: RootedNativeApplicationInput<'_>,
) -> Result<Option<CompiledNativeApplicationImage>, BuildOneError> {
    let trace_timings = crate::compiler_timings::native_enabled();
    let reuse = super::super::core_reuse::CoreReuse::for_input(
        native_cache_root,
        image_stem,
        cores,
        &input,
    );
    if let Some(image) = load_rooted_reuse(reuse.as_ref(), vm_dir, trace_timings)? {
        return Ok(Some(image));
    }
    let started = Instant::now();
    let mut previous = started;
    let mut mark = |phase: &str| {
        if trace_timings {
            let now = Instant::now();
            eprintln!(
                "terlc native-aot: rooted.{phase}: +{}ms total={}ms",
                now.duration_since(previous).as_millis(),
                now.duration_since(started).as_millis(),
            );
            previous = now;
        }
    };
    let RootedNativeApplicationInput {
        roots,
        debug_inputs,
        policy,
        incremental,
    } = input;
    let mut rooted = crate::compiler::native_ir::rooted_application_to_function_roots(cores, roots)
        .map_err(|error| BuildOneError::Message(error.to_string()))?;
    mark("borrowed-root-pruning");
    crate::compiler::native_ir::resolve_typed_mutable_receiver_calls(&mut rooted)
        .map_err(|error| BuildOneError::Message(error.to_string()))?;
    mark("mutable-receivers");
    crate::compiler::native_ir::prune_application_to_function_roots(&mut rooted, roots)
        .map_err(|error| BuildOneError::Message(error.to_string()))?;
    mark("root-pruning");
    release_frontend_binding_evidence(&mut rooted, trace_timings);
    let sites = OperationSites::extract(&mut rooted);
    let ir = lowering_cache(reuse.as_ref(), &rooted);
    let rooted = rooted.iter().collect::<Vec<_>>();
    let application_identity = application_identity(roots)?;
    let image = compile_native_application_image_with_identity(NativeApplicationCompileRequest {
        vm_dir,
        native_cache_root,
        image_stem,
        cores: NativeApplicationCores::Borrowed(&rooted),
        debug_inputs,
        policy,
        incremental,
        application_identity: Some(application_identity),
        ir,
        sites: Some(sites),
    })?;
    if let (Some(reuse), Some(image)) = (&reuse, &image) {
        reuse.publish(image);
    }
    Ok(image)
}

/// Resolves checked receivers before pruning the owned application graph.
///
/// Pruning unresolved receiver syntax must conservatively retain every method
/// with the same name. Resolving first converts it to one exact call and keeps
/// broad provider graphs out of focused native images.
pub(in crate::commands::build::vm_artifact) fn compile_owned_rooted_native_application_image(
    vm_dir: &Path,
    native_cache_root: &Path,
    image_stem: &str,
    mut cores: Vec<CoreModule>,
    input: RootedNativeApplicationInput<'_>,
) -> Result<Option<CompiledNativeApplicationImage>, BuildOneError> {
    let trace_timings = crate::compiler_timings::native_enabled();
    let reuse = super::super::core_reuse::CoreReuse::for_input(
        native_cache_root,
        image_stem,
        &cores.iter().collect::<Vec<_>>(),
        &input,
    );
    if let Some(image) = load_rooted_reuse(reuse.as_ref(), vm_dir, trace_timings)? {
        return Ok(Some(image));
    }
    let started = Instant::now();
    let mut previous = started;
    let mut mark = |phase: &str| {
        if trace_timings {
            let now = Instant::now();
            eprintln!(
                "terlc native-aot: rooted.{phase}: +{}ms total={}ms",
                now.duration_since(previous).as_millis(),
                now.duration_since(started).as_millis(),
            );
            previous = now;
        }
    };
    let RootedNativeApplicationInput {
        roots,
        debug_inputs,
        policy,
        incremental,
    } = input;
    crate::compiler::native_ir::resolve_typed_mutable_receiver_calls(&mut cores)
        .map_err(|error| BuildOneError::Message(error.to_string()))?;
    mark("owned-mutable-receivers");
    crate::compiler::native_ir::prune_application_to_function_roots(&mut cores, roots)
        .map_err(|error| BuildOneError::Message(error.to_string()))?;
    mark("owned-root-pruning");
    release_frontend_binding_evidence(&mut cores, trace_timings);
    mark("owned-release-evidence");
    let sites = OperationSites::extract(&mut cores);
    let ir = lowering_cache(reuse.as_ref(), &cores);
    let application_identity = application_identity(roots)?;
    let image = compile_native_application_image_with_identity(NativeApplicationCompileRequest {
        vm_dir,
        native_cache_root,
        image_stem,
        cores: NativeApplicationCores::Owned(cores),
        debug_inputs,
        policy,
        incremental,
        application_identity: Some(application_identity),
        ir,
        sites: Some(sites),
    })?;
    if let (Some(reuse), Some(image)) = (&reuse, &image) {
        reuse.publish(image);
    }
    Ok(image)
}

/// At this point the graph is fully checked, rooted and independent of
/// physical source coordinates. The full image stamp was checked earlier.
fn lowering_cache<'a>(
    reuse: Option<&'a super::super::core_reuse::CoreReuse>,
    cores: &[CoreModule],
) -> Option<(&'a IrReuse, String)> {
    let cache = &reuse?.ir;
    let identity = super::super::core_reuse::checked_modules_digest(cores.iter()).ok()?;
    Some((cache, identity))
}

fn application_identity(roots: &[(String, String, usize)]) -> Result<&str, BuildOneError> {
    roots
        .first()
        .map(|(module, _, _)| module.as_str())
        .ok_or_else(|| {
            BuildOneError::Message(
                "error[native_ir.root]: rooted native application requires an executable root"
                    .to_string(),
            )
        })
}

#[derive(Clone, Copy)]
pub(in crate::commands::build::vm_artifact) enum RootedCacheDisposition {
    Disabled,
    Invalidated,
    Hit,
}

pub(in crate::commands::build::vm_artifact) fn trace_rooted_cache(
    enabled: bool,
    disposition: RootedCacheDisposition,
) {
    if enabled {
        eprintln!("{}", rooted_cache_event(disposition));
    }
}

pub(in crate::commands::build::vm_artifact) fn rooted_cache_event(
    disposition: RootedCacheDisposition,
) -> &'static str {
    match disposition {
        RootedCacheDisposition::Disabled => {
            "terlc native-aot: rooted.cache: cache-miss-reason=incremental_reuse_disabled"
        }
        RootedCacheDisposition::Invalidated => {
            "terlc native-aot: rooted.cache: cache-miss-reason=checked_core_or_artifact_changed"
        }
        RootedCacheDisposition::Hit => {
            "terlc native-aot: rooted.cache: cache-hit=verified_checked_core_image"
        }
    }
}

fn load_rooted_reuse(
    reuse: Option<&super::super::core_reuse::CoreReuse>,
    vm_dir: &Path,
    trace_timings: bool,
) -> Result<Option<CompiledNativeApplicationImage>, BuildOneError> {
    let Some(reuse) = reuse else {
        trace_rooted_cache(trace_timings, RootedCacheDisposition::Disabled);
        return Ok(None);
    };
    let image = reuse.load(vm_dir)?;
    trace_rooted_cache(
        trace_timings,
        if image.is_some() {
            RootedCacheDisposition::Hit
        } else {
            RootedCacheDisposition::Invalidated
        },
    );
    Ok(image)
}

/// Releases frontend-only identity evidence after executable-root pruning.
pub(in crate::commands::build::vm_artifact) fn release_frontend_binding_evidence(
    cores: &mut [CoreModule],
    trace: bool,
) {
    let mut bindings = 0_usize;
    let mut references = 0_usize;
    for core in cores {
        bindings = bindings.saturating_add(core.binding_identities.bindings.len());
        references = references.saturating_add(core.binding_identities.references.len());
        core.binding_identities = Default::default();
    }
    if trace {
        eprintln!(
            "terlc native-aot: rooted.release-evidence: bindings={bindings} references={references}"
        );
    }
}
