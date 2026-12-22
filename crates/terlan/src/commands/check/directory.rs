/// Executes directory checking with incremental interface cache support.
///
/// Inputs:
/// - `path`: directory path to scan for `.terl` source files.
/// - `state`: parsed global CLI state, including cache, incremental mode,
///   diagnostic format, native policy, and invalidation tracing.
/// - `phase_manifest_path`: optional manifest file or directory path.
///
/// Output:
/// - `ExitCode::SUCCESS` when all selected modules check successfully.
/// - `ExitCode::from(1)` for source discovery, parse, resolve, typecheck,
///   cache, manifest, native policy, or write failures.
///
/// Transformation:
/// - Discovers Terlan source files, builds interface cache entries, selects
///   modules requiring recheck, typechecks those modules, writes dependency
///   manifests, and emits optional phase manifests.
pub(crate) fn run_check_dir(
    path: &str,
    mut state: CliState,
    phase_manifest_path: Option<&Path>,
    resolved_roots: Option<&[std::path::PathBuf]>,
) -> ExitCode {
    let dir = Path::new(path);
    let cache_dir = state
        .cache_dir
        .clone()
        .unwrap_or_else(|| dir.join(".terlan"));
    state.cache_dir = Some(cache_dir.clone());
    if let Err(err) = fs::create_dir_all(&cache_dir) {
        eprintln!("cannot create cache directory: {}", err);
        return ExitCode::from(1);
    }
    let syntax_contract_identity = match current_syntax_contract_identity() {
        Ok(identity) => identity,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::from(1);
        }
    };
    let phase_manifest_root = match phase_manifest_path {
        Some(path) => {
            if path.extension().is_none() {
                if let Err(err) = fs::create_dir_all(path) {
                    eprintln!(
                        "cannot create phase manifest directory {}: {}",
                        path.display(),
                        err
                    );
                    return ExitCode::from(1);
                }
            }
            Some(path.to_owned())
        }
        None => None,
    };

    let files = match crate::formal_pipeline::terlan_sources_in_dir(dir) {
        Ok(files) => files,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::from(1);
        }
    };

    let mut parsed_modules = Vec::new();
    let mut new_interfaces: HashMap<String, String> = HashMap::new();
    let mut previous_interfaces: HashMap<String, String> = HashMap::new();
    let mut previous_dependencies = HashMap::new();
    let mut changed_sources = BTreeSet::new();
    let mut changed_interfaces = BTreeSet::new();

    let syntax_cache = crate::formal_pipeline::source_artifacts::open(&cache_dir);
    for file in &files {
        let path_text = file.to_string_lossy().to_string();
        let source = match crate::support::read_file(&path_text) {
            Ok(source) => source,
            Err(message) => {
                eprintln!("{}", message);
                return ExitCode::from(1);
            }
        };
        if let Err(message) = validate_native_policy(&source, state.native_policy) {
            eprintln!("{}", message);
            return ExitCode::from(1);
        }
        let syntax_output = match crate::formal_pipeline::source_artifacts::parse(
            syntax_cache.as_ref(),
            &path_text,
            &source,
        ) {
            Ok(output) => output,
            Err(crate::terlan_syntax::ebnf::EbnfCompileError::Parse(message, span)) => {
                crate::support::emit_diagnostic(
                    "parse_error",
                    &message,
                    &path_text,
                    span.start,
                    span.end,
                    state.diagnostic_format,
                );
                if let Some(manifest_root) = phase_manifest_root.as_deref() {
                    let module_name = file
                        .file_stem()
                        .and_then(|value| value.to_str())
                        .unwrap_or("unparsed");
                    let manifest_path = check_dir_phase_manifest_path(manifest_root, module_name);
                    let parse_output = create_phase(
                        "parse",
                        "error",
                        vec![PhaseManifestDiagnostic {
                            code: "parse_error",
                            severity: "error",
                            message: message.clone(),
                            path: path_text.clone(),
                            span_start: span.start,
                            span_end: span.end,
                            ..Default::default()
                        }],
                    );
                    if let Err(manifest_err) = emit_phase_manifest(
                        &manifest_path,
                        PhaseManifestIdentity {
                            source_path: &path_text,
                            module_name: None,
                            source_hash: fingerprint(source.as_bytes()),
                            interface_hash: 0,
                            interface_doc_hash: 0,
                            core_ir_hash: 0,
                        },
                        PhaseManifestCoreProofCoverage::default(),
                        &[],
                        &[
                            parse_output,
                            create_phase("macro_expansion", "skipped", Vec::new()),
                            create_phase("include_expansion", "skipped", Vec::new()),
                            create_phase("resolve", "skipped", Vec::new()),
                            create_phase("typecheck", "skipped", Vec::new()),
                            create_phase("core", "skipped", Vec::new()),
                        ],
                    ) {
                        eprintln!("failed to write phase manifest: {}", manifest_err);
                        return ExitCode::from(1);
                    }
                }
                return ExitCode::from(1);
            }
            Err(crate::terlan_syntax::ebnf::EbnfCompileError::Serialize(message)) => {
                eprintln!("{}", message);
                if let Some(manifest_root) = phase_manifest_root.as_deref() {
                    let module_name = file
                        .file_stem()
                        .and_then(|value| value.to_str())
                        .unwrap_or("unparsed");
                    let manifest_path = check_dir_phase_manifest_path(manifest_root, module_name);
                    let parse_output = create_phase(
                        "parse",
                        "error",
                        vec![PhaseManifestDiagnostic {
                            code: "SYNTAX_OUTPUT_ERROR",
                            severity: "error",
                            message,
                            path: path_text.clone(),
                            span_start: 0,
                            span_end: 0,
                            ..Default::default()
                        }],
                    );
                    if let Err(manifest_err) = emit_phase_manifest(
                        &manifest_path,
                        PhaseManifestIdentity {
                            source_path: &path_text,
                            module_name: None,
                            source_hash: fingerprint(source.as_bytes()),
                            interface_hash: 0,
                            interface_doc_hash: 0,
                            core_ir_hash: 0,
                        },
                        PhaseManifestCoreProofCoverage::default(),
                        &[],
                        &[
                            parse_output,
                            create_phase("macro_expansion", "skipped", Vec::new()),
                            create_phase("include_expansion", "skipped", Vec::new()),
                            create_phase("resolve", "skipped", Vec::new()),
                            create_phase("typecheck", "skipped", Vec::new()),
                            create_phase("core", "skipped", Vec::new()),
                        ],
                    ) {
                        eprintln!("failed to write phase manifest: {}", manifest_err);
                        return ExitCode::from(1);
                    }
                }
                return ExitCode::from(1);
            }
        };
        let (syntax_output, macro_expansion_diagnostics) = expand_syntax_raw_macros(syntax_output);
        if !macro_expansion_diagnostics.is_empty() {
            for diag in &macro_expansion_diagnostics {
                crate::support::emit_diagnostic(
                    "type_error",
                    &diag.message,
                    &path_text,
                    diag.span.start,
                    diag.span.end,
                    state.diagnostic_format,
                );
            }
            if let Some(manifest_root) = phase_manifest_root.as_deref() {
                let module_name = file
                    .file_stem()
                    .and_then(|value| value.to_str())
                    .unwrap_or("unparsed");
                let manifest_path = check_dir_phase_manifest_path(manifest_root, module_name);
                let macro_output = create_phase(
                    "macro_expansion",
                    "error",
                    macro_expansion_diagnostics
                        .iter()
                        .map(|diag| PhaseManifestDiagnostic {
                            code: "macro_expansion_error",
                            severity: "error",
                            message: diag.message.clone(),
                            path: path_text.clone(),
                            span_start: diag.span.start,
                            span_end: diag.span.end,
                            ..Default::default()
                        })
                        .collect(),
                );
                if let Err(manifest_err) = emit_phase_manifest(
                    &manifest_path,
                    PhaseManifestIdentity {
                        source_path: &path_text,
                        module_name: None,
                        source_hash: fingerprint(source.as_bytes()),
                        interface_hash: 0,
                        interface_doc_hash: 0,
                        core_ir_hash: 0,
                    },
                    PhaseManifestCoreProofCoverage::default(),
                    &[],
                    &[
                        create_phase("parse", "ok", Vec::new()),
                        macro_output,
                        create_phase("include_expansion", "skipped", Vec::new()),
                        create_phase("resolve", "skipped", Vec::new()),
                        create_phase("typecheck", "skipped", Vec::new()),
                        create_phase("core", "skipped", Vec::new()),
                    ],
                ) {
                    eprintln!("failed to write phase manifest: {}", manifest_err);
                    return ExitCode::from(1);
                }
            }
            return ExitCode::from(1);
        }

        let module_name = syntax_output.module_name.clone();
        if let Err(message) = validate_module_layout(dir, file, &module_name) {
            crate::support::emit_diagnostic(
                "module_layout_error",
                &message,
                &path_text,
                0,
                0,
                state.diagnostic_format,
            );
            if let Some(manifest_root) = phase_manifest_root.as_deref() {
                let manifest_path = check_dir_phase_manifest_path(manifest_root, &module_name);
                let layout_output = create_phase(
                    "resolve",
                    "error",
                    vec![PhaseManifestDiagnostic {
                        code: "module_layout_error",
                        severity: "error",
                        message,
                        path: path_text.clone(),
                        span_start: 0,
                        span_end: 0,
                        ..Default::default()
                    }],
                );
                if let Err(manifest_err) = emit_phase_manifest(
                    &manifest_path,
                    PhaseManifestIdentity {
                        source_path: &path_text,
                        module_name: Some(module_name.as_str()),
                        source_hash: fingerprint(source.as_bytes()),
                        interface_hash: 0,
                        interface_doc_hash: 0,
                        core_ir_hash: 0,
                    },
                    PhaseManifestCoreProofCoverage::default(),
                    &[],
                    &[
                        create_phase("parse", "ok", Vec::new()),
                        create_phase("macro_expansion", "ok", Vec::new()),
                        create_phase("include_expansion", "skipped", Vec::new()),
                        layout_output,
                        create_phase("typecheck", "skipped", Vec::new()),
                        create_phase("core", "skipped", Vec::new()),
                    ],
                ) {
                    eprintln!("failed to write phase manifest: {}", manifest_err);
                    return ExitCode::from(1);
                }
            }
            return ExitCode::from(1);
        }

        parsed_modules.push((file.clone(), source, syntax_output));
    }

    let target_profile_input = TargetInferenceInput::from_syntax_modules(
        parsed_modules
            .iter()
            .map(|(_, _, syntax_output)| syntax_output),
    );
    let target_profile =
        match effective_check_target_profile_from_input(target_profile_input, state.target_profile)
        {
            Ok(target_profile) => target_profile,
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
        };

    let dependencies =
        match super::dependencies::inventory(dir, resolved_roots, syntax_cache.as_ref(), &state) {
            Ok(dependencies) => dependencies,
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(1);
            }
        };
    if !super::dependencies::valid_dependencies(
        parsed_modules.iter().map(|(_, _, syntax)| syntax),
        &dependencies.sources,
        &state,
    ) {
        return ExitCode::from(1);
    }
    let has_dependencies = !dependencies.sources.is_empty();
    let inventory = evidence::Directory {
        local: &parsed_modules,
        dependencies: &dependencies.sources,
        cache_dir: &cache_dir,
        cache: syntax_cache.as_ref(),
        dependency_identity: dependencies.identity,
    };
    let traits = inventory.trait_interfaces();
    let reader = terlan_storage::interface_cache::CheckedReader::open(&cache_dir);
    for (_, source, syntax_output) in &parsed_modules {
        let module_name = &syntax_output.module_name;
        let interface = syntax_module_output_to_interface_with_traits(syntax_output, &traits);
        let interface_text = interface.to_terlan_interface_text();
        let interface_type_hash = fingerprint(interface.to_terlan_interface_type_text().as_bytes());
        let previous_manifest = reader
            .as_ref()
            .and_then(|reader| reader.read(module_name))
            .and_then(|(stored, text)| {
                // Replacing different interface bytes clears their manifest.
                // Never accept that old manifest for the current scan.
                let replaced = text != interface_text.as_bytes();
                if state.trace_invalidation {
                    previous_interfaces.insert(
                        module_name.clone(),
                        String::from_utf8(text).unwrap_or_default(),
                    );
                }
                if replaced {
                    changed_sources.insert(module_name.clone());
                }
                crate::commands::interface_cache::decode_manifest(module_name, stored)
            });
        new_interfaces.insert(module_name.clone(), interface_text);
        if previous_manifest
            .as_ref()
            .is_none_or(|manifest| manifest.interface_hash != interface_type_hash)
        {
            changed_interfaces.insert(module_name.clone());
        }
        let source_hash = fingerprint(source.as_bytes());
        if let Some(manifest) =
            previous_manifest.filter(|m| m.syntax_contract_identity == syntax_contract_identity)
        {
            if manifest.source_hash != source_hash {
                changed_sources.insert(module_name.clone());
            }
            previous_dependencies.insert(module_name.clone(), manifest.dependencies);
        } else {
            changed_sources.insert(module_name.clone());
        }
    }
    drop(reader);
    drop(traits);

    let mut modules_to_check = changed_sources.clone();
    if !state.incremental {
        modules_to_check.extend(
            parsed_modules
                .iter()
                .map(|(_, _, syntax_output)| syntax_output.module_name.clone()),
        );
    }
    if !changed_interfaces.is_empty() {
        for (_, _, syntax_output) in &parsed_modules {
            if crate::formal_pipeline::syntax_module_imports_changed_interface(
                syntax_output,
                &changed_interfaces,
            ) {
                modules_to_check.insert(syntax_output.module_name.clone());
            }
        }
    }

    let interface_publications = new_interfaces
        .iter()
        .map(
            |(module, interface)| crate::commands::interface_cache::InterfacePublication {
                module: module.clone(),
                interface: interface.clone(),
                manifest: None,
            },
        )
        .collect::<Vec<_>>();
    if let Err(err) = crate::commands::interface_cache::publish_directory(
        &cache_dir,
        dir,
        &interface_publications,
    ) {
        eprintln!("failed to publish interface cache: {err}");
        return ExitCode::from(1);
    }

    let incremental = state.incremental && phase_manifest_root.is_none();
    let direct_vm =
        incremental && target_profile == crate::validation::target_profile::TargetProfile::Vm;
    let local_edit = direct_vm && !has_dependencies && changed_interfaces.is_empty();
    let graph = inventory.load(
        &previous_dependencies,
        incremental && (modules_to_check.is_empty() || local_edit),
        &format!("{:?}/{:?}", state.native_policy, target_profile),
        state.timings,
    );
    drop(dependencies);
    let source_graph = graph.as_ref().filter(|_| has_dependencies);

    // An empty dependency scan can mean the final provider was removed.
    // Compare against the same manifest used for source invalidation, even
    // when this check has only local and standard interfaces left.
    if let Some(graph) = graph.as_ref().filter(|_| state.incremental) {
        for (file, _, syntax) in &parsed_modules {
            if modules_to_check.contains(&syntax.module_name) {
                continue;
            }
            let current =
                collect_syntax_dependency_hashes(syntax, graph.interfaces(), Some(file), None);
            if previous_dependencies.get(&syntax.module_name) != Some(&current) {
                modules_to_check.insert(syntax.module_name.clone());
            }
        }
    }

    // Reuse provider summaries for this scan only. Lookup still resolves
    // the path relative to each consumer and compares the source bytes.
    let mut summaries = crate::formal_pipeline::LinkInterfaces::for_directory(
        parsed_modules
            .iter()
            .map(|(_, _, syntax)| syntax.module_name.clone()),
    );
    let mut has_errors = false;
    for (file, source, syntax_output) in &parsed_modules {
        let module_name = &syntax_output.module_name;
        if !modules_to_check.contains(module_name) {
            continue;
        }
        if state.trace_invalidation {
            println!("RECHECK {}", module_name);
        }
        if changed_interfaces.contains(module_name)
            && previous_interfaces
                .get(module_name)
                .is_some_and(|previous| !previous.is_empty())
            && state.trace_invalidation
        {
            println!("INTERFACE_CHANGED {}", module_name);
        }

        if direct_vm {
            state.target_profile = target_profile;
            match crate::commands::build::vm_artifact::compile_checked_vm_artifacts_with_interfaces(
                &file.to_string_lossy(),
                source,
                &state,
                TargetProfileCheckOptions::default(),
                match source_graph {
                    Some(graph) => crate::formal_pipeline::InterfaceInputs::new(
                        state.cache_dir.as_deref(),
                        Some(graph),
                    ),
                    None => crate::formal_pipeline::InterfaceInputs::linked(
                        state.cache_dir.as_deref(),
                        &mut summaries,
                    ),
                },
            ) {
                Ok(_) => continue,
                Err(_) => {
                    has_errors = true;
                    continue;
                }
            }
        }

        let graph = graph.as_ref().expect("non-VM recheck requires a graph");
        let interfaces = graph.interfaces();
        let (mut syntax_output, imported_macro_diagnostics) =
            expand_syntax_macros_with_interfaces(syntax_output.clone(), interfaces);
        if !imported_macro_diagnostics.is_empty() {
            for diag in &imported_macro_diagnostics {
                crate::support::emit_diagnostic(
                    "type_error",
                    &diag.message,
                    &file.to_string_lossy(),
                    diag.span.start,
                    diag.span.end,
                    state.diagnostic_format,
                );
            }
            has_errors = true;
            continue;
        }
        if let Err(error) = expand_syntax_shape_imports(&mut syntax_output, interfaces) {
            let (message, span_start, span_end) = match error {
                crate::terlan_syntax::ebnf::EbnfCompileError::Parse(message, span) => {
                    (message, span.start, span.end)
                }
                crate::terlan_syntax::ebnf::EbnfCompileError::Serialize(message) => (message, 0, 0),
            };
            crate::support::emit_diagnostic(
                "type_error",
                &message,
                &file.to_string_lossy(),
                span_start,
                span_end,
                state.diagnostic_format,
            );
            return ExitCode::from(1);
        }

        let mut resolved = graph.resolve(&syntax_output);
        let providers = Some(graph.providers());
        let resolve_diagnostics = crate::formal_pipeline::resolution_metadata::emit_diagnostics(
            &mut resolved,
            &file.to_string_lossy(),
            state.diagnostic_format,
        );
        has_errors = has_errors || !resolve_diagnostics.is_empty();
        let (syntax_output, include_expansion_diagnostics) =
            expand_syntax_includes(syntax_output, &resolved);
        let include_diagnostics = include_expansion_diagnostics
            .iter()
            .map(|diag| PhaseManifestDiagnostic {
                code: "include_expansion_error",
                severity: "error",
                message: diag.message.clone(),
                path: file.to_string_lossy().into_owned(),
                span_start: diag.span.start,
                span_end: diag.span.end,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        for diag in &include_expansion_diagnostics {
            crate::support::emit_diagnostic(
                "type_error",
                &diag.message,
                &file.to_string_lossy(),
                diag.span.start,
                diag.span.end,
                state.diagnostic_format,
            );
        }
        has_errors = has_errors || !include_expansion_diagnostics.is_empty();

        let (diagnostics, checked_inputs) = crate::terlan_typeck::checked_lowering::capture(|| {
            if include_expansion_diagnostics.is_empty() {
                let mut diagnostics = type_check_syntax_module_output_with_template_inputs(
                    &syntax_output,
                    &resolved,
                    file,
                    providers,
                )
                .diagnostics;
                diagnostics.extend(check_config_declarations_syntax_output(&syntax_output));
                diagnostics
            } else {
                Vec::new()
            }
        });
        for diag in &diagnostics {
            let is_warning = matches!(diag.severity, crate::terlan_typeck::DiagSeverity::Warning);
            has_errors = has_errors || !is_warning;
            let kind = crate::support::diagnostic_kind_for_message(
                if is_warning { "warning" } else { "type_error" },
                &diag.message,
            );
            crate::support::emit_diagnostic(
                kind,
                &diag.message,
                &file.to_string_lossy(),
                diag.span.start,
                diag.span.end,
                state.diagnostic_format,
            );
        }
        let mut core = checked_inputs.lower(|| {
            crate::terlan_typeck::lower_with_provider_aliases(&syntax_output, &resolved, providers)
        });
        core.source.source_path = Some(file.to_string_lossy().into_owned());
        let has_blocking_errors = !resolve_diagnostics.is_empty()
            || !include_expansion_diagnostics.is_empty()
            || diagnostics
                .iter()
                .any(|diag| !matches!(diag.severity, crate::terlan_typeck::DiagSeverity::Warning));
        let target_profile_diagnostics = if has_blocking_errors {
            Vec::new()
        } else {
            target_profile_checks_with_options(
                &core,
                target_profile,
                TargetProfileCheckOptions::default(),
            )
            .into_iter()
            .map(|violation| PhaseManifestDiagnostic {
                code: violation.code,
                severity: "error",
                message: violation.message,
                path: file.to_string_lossy().into_owned(),
                span_start: 0,
                span_end: 0,
                ..Default::default()
            })
            .collect::<Vec<_>>()
        };
        for diag in &target_profile_diagnostics {
            crate::support::emit_diagnostic(
                diag.code,
                &diag.message,
                &file.to_string_lossy(),
                diag.span_start,
                diag.span_end,
                state.diagnostic_format,
            );
        }
        has_errors = has_errors || !target_profile_diagnostics.is_empty();
        if let Some(manifest_root) = phase_manifest_root.as_deref() {
            let module_interface = &core.interface;
            let typecheck_diagnostics = diagnostics
                .iter()
                .map(|diag| PhaseManifestDiagnostic {
                    code: if matches!(diag.severity, crate::terlan_typeck::DiagSeverity::Warning) {
                        "type_warning"
                    } else if crate::support::diagnostic_kind_for_message(
                        "type_error",
                        &diag.message,
                    ) == "module_import"
                    {
                        "module_import"
                    } else {
                        "type_error"
                    },
                    severity: if matches!(
                        diag.severity,
                        crate::terlan_typeck::DiagSeverity::Warning
                    ) {
                        "warning"
                    } else {
                        "error"
                    },
                    message: diag.message.clone(),
                    path: file.to_string_lossy().into_owned(),
                    span_start: diag.span.start,
                    span_end: diag.span.end,
                    ..Default::default()
                })
                .collect::<Vec<_>>();
            let include_output = create_phase(
                "include_expansion",
                if include_expansion_diagnostics.is_empty() {
                    "ok"
                } else {
                    "error"
                },
                include_diagnostics,
            );
            let type_output = create_phase(
                "typecheck",
                if diagnostics.iter().any(|diag| {
                    !matches!(diag.severity, crate::terlan_typeck::DiagSeverity::Warning)
                }) {
                    "failed"
                } else {
                    if diagnostics.is_empty() {
                        "ok"
                    } else {
                        "warning"
                    }
                },
                typecheck_diagnostics,
            );
            let resolve_output = create_phase(
                "resolve",
                if resolve_diagnostics.is_empty() {
                    "ok"
                } else {
                    "error"
                },
                resolve_diagnostics,
            );
            let macro_output = create_phase("macro_expansion", "ok", Vec::new());
            let core_output = create_phase(
                "core",
                if has_blocking_errors {
                    "skipped"
                } else if target_profile_diagnostics.is_empty() {
                    "ok"
                } else {
                    "error"
                },
                target_profile_diagnostics.clone(),
            );
            let core_ir_hash = if has_blocking_errors || !target_profile_diagnostics.is_empty() {
                0
            } else {
                fingerprint(core.contract_text().as_bytes())
            };
            let core_proof_coverage =
                if has_blocking_errors || !target_profile_diagnostics.is_empty() {
                    PhaseManifestCoreProofCoverage::default()
                } else {
                    PhaseManifestCoreProofCoverage::from_core_metadata(&core.metadata)
                };
            let manifest_path = check_dir_phase_manifest_path(manifest_root, module_name);
            if let Err(err) = emit_phase_manifest(
                &manifest_path,
                PhaseManifestIdentity {
                    source_path: &file.to_string_lossy(),
                    module_name: Some(syntax_output.module_name.as_str()),
                    source_hash: fingerprint(source.as_bytes()),
                    interface_hash: fingerprint(
                        module_interface.to_terlan_interface_type_text().as_bytes(),
                    ),
                    interface_doc_hash: fingerprint(
                        module_interface.to_terlan_interface_doc_text().as_bytes(),
                    ),
                    core_ir_hash,
                },
                core_proof_coverage,
                &collect_syntax_dependency_hashes(&syntax_output, interfaces, Some(file), None),
                &[
                    create_phase("parse", "ok", Vec::new()),
                    macro_output,
                    include_output,
                    resolve_output,
                    type_output,
                    core_output,
                ],
            ) {
                eprintln!("failed to write phase manifest: {}", err);
                return ExitCode::from(1);
            }
        }

        // Failed checks must remain eligible for the next incremental pass.
        if has_blocking_errors || !target_profile_diagnostics.is_empty() {
            continue;
        }
        let dependency_hashes =
            collect_syntax_dependency_hashes(&syntax_output, interfaces, Some(file), None);
        let manifest = DependencyManifest {
            module: module_name.clone(),
            syntax_contract_identity: syntax_contract_identity.clone(),
            source_hash: fingerprint(source.as_bytes()),
            interface_hash: fingerprint(core.interface.to_terlan_interface_type_text().as_bytes()),
            interface_doc_hash: fingerprint(
                core.interface.to_terlan_interface_doc_text().as_bytes(),
            ),
            dependencies: dependency_hashes,
        };
        let publication = crate::commands::interface_cache::InterfacePublication {
            module: module_name.clone(),
            interface: new_interfaces
                .get(module_name)
                .cloned()
                .unwrap_or_else(|| core.interface.to_terlan_interface_text()),
            manifest: Some(manifest),
        };
        if let Err(err) =
            crate::commands::interface_cache::publish_checked_source(&cache_dir, file, &publication)
        {
            eprintln!("failed to publish dependency state: {err}");
            return ExitCode::from(1);
        }
        if state.incremental
            && target_profile == crate::validation::target_profile::TargetProfile::Vm
        {
            state.target_profile = target_profile;
            if let Err(exit_code) =
                crate::commands::build::vm_artifact::publish_checked_vm_artifacts(
                    &file.to_string_lossy(),
                    source,
                    &syntax_output,
                    interfaces,
                    &core,
                    &state,
                )
            {
                return exit_code;
            }
        }
    }

    if has_errors {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// Computes the per-module phase-manifest path for a directory check.
///
/// Inputs:
/// - `root`: requested phase-manifest path, either a directory-like path or a
///   file path.
/// - `module`: module name used in the generated file name.
///
/// Output:
/// - Concrete path for this module's manifest.
///
/// Transformation:
/// - Treats extensionless roots as directories and roots with extensions as
///   filename stems.
pub(super) fn check_dir_phase_manifest_path(root: &Path, module: &str) -> PathBuf {
    if root.extension().is_none() {
        root.join(format!("{module}.phase-manifest.json"))
    } else {
        let stem = root
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("check");
        root.with_file_name(format!("{stem}.{module}.phase-manifest.json"))
    }
}
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::commands::artifacts::{
    collect_syntax_dependency_hashes, fingerprint, DependencyManifest,
};
use crate::commands::source_layout::validate_module_layout;
use crate::formal_pipeline::interface_graph::evidence;
use crate::terlan_hir::{
    expand_syntax_shape_imports, syntax_module_output_to_interface_with_traits,
};
use crate::terlan_typeck::{
    expand_syntax_includes, expand_syntax_macros_with_interfaces, expand_syntax_raw_macros,
};
use crate::validation::native_policy::validate_native_policy;
use crate::validation::phase_manifest::{
    create_phase, current_syntax_contract_identity, emit_phase_manifest,
    PhaseManifestCoreProofCoverage, PhaseManifestDiagnostic, PhaseManifestIdentity,
};
use crate::validation::{
    config_contract::check_config_declarations_syntax_output,
    target_profile::{
        target_profile_checks_with_options, TargetInferenceInput, TargetProfileCheckOptions,
    },
    template_contract::type_check_syntax_module_output_with_template_inputs,
};
use crate::CliState;

use super::command::effective_check_target_profile_from_input;
