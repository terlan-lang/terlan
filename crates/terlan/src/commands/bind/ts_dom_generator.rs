mod alias_members;
mod contract_helpers;
mod standard_alias_defaults;
mod standard_record_aliases;
mod type_resolution;
use contract_helpers::render_module_test;

#[cfg(test)]
#[path = "ts_dom_generator_test.rs"]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::commands::artifacts::{fingerprint, DependencyManifest};
use crate::validation::phase_manifest::current_syntax_contract_identity;

use super::ts_dom_manifest::{render_binding_manifest, render_skipped_manifest};
use super::ts_dom_module_mapping::{
    map_declarations, map_ts_declarations_to_dom_modules, terlan_type_name, DomMemberPlan,
    DomMethodPlan, DomModuleMapping, DomModulePlan, DomParamPlan, DomPropertyPlan,
};
use super::ts_generated_artifact::{canonicalize, sha256_hex, GeneratedBindingFileHash};
use super::ts_input_manifest::{load_ts_input_manifest, safe_repo_relative_path, TsInputManifest};
use super::ts_parser_adapter::{parse_ts_declaration_file, TsDeclaration, TsDeclarationFile};

/// Dynamic generated file emitted by the TypeScript DOM binding generator.
///
/// Inputs:
/// - Created from DOM module plans and binding manifest metadata.
///
/// Output:
/// - Repository-relative output path plus deterministic contents.
///
/// Transformation:
/// - Separates generation planning from filesystem writes so tests can inspect
///   generated artifacts before materialization.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GeneratedBindingFile {
    path: String,
    contents: String,
}

/// Generates JS DOM bindings from a pinned TypeScript input manifest.
///
/// Inputs:
/// - `repo_root`: repository root used to resolve manifest inputs.
/// - `manifest_path`: manifest path, absolute or relative to `repo_root`.
/// - `out_dir`: empty destination directory for generated files.
///
/// Output:
/// - `Ok(())` when generated files are written.
/// - `Err(String)` when manifest validation, parsing, mapping, or filesystem
///   writing fails.
///
/// Transformation:
/// - Loads the pinned input manifest, parses each `.d.ts` input with Oxc,
///   builds `std.js.Dom.*` module plans, emits source/interface/summary files,
///   and writes a generated binding manifest.
pub(super) fn generate_js_dom_bindings(
    repo_root: &Path,
    manifest_path: &Path,
    out_dir: &Path,
) -> Result<(), String> {
    ensure_empty_output_dir(out_dir)?;
    let manifest = load_ts_input_manifest(repo_root, manifest_path)?;
    let declarations = parse_manifest_inputs(repo_root, &manifest)?;
    let mut mapping = map_ts_declarations_to_dom_modules(&declarations);
    alias_members::expand(&mut mapping);
    type_resolution::qualify(&mut mapping);
    let files = generated_files(&manifest, manifest_path, &mapping)?;
    write_generated_files(out_dir, &files)
}

/// Generates bindings from compiler-constructed, already pinned input
/// metadata. Both direct declaration and package-owned manifest inputs use
/// this path after their input hashes have been verified.
pub(super) fn generate_js_dom_bindings_from_manifest(
    repo_root: &Path,
    manifest_path: &Path,
    out_dir: &Path,
    mut manifest: TsInputManifest,
) -> Result<TsInputManifest, String> {
    ensure_empty_output_dir(out_dir)?;
    super::ts_input_manifest::validate_ts_input_manifest(repo_root, &manifest)?;
    let graph = manifest.generator.profile == "typescript-declarations";
    let declarations = if graph {
        super::ts_parser_adapter::load_declaration_graph(repo_root, &mut manifest)?
    } else {
        parse_manifest_inputs(repo_root, &manifest)?
    };
    let mut mapping = map_declarations(&declarations, graph);
    alias_members::expand(&mut mapping);
    type_resolution::qualify(&mut mapping);
    if graph {
        alias_members::expose_record_children(&mut mapping);
        expand_optional_receiver_methods(&mut mapping);
        retain_indexed_result_types(&mut mapping);
    }
    let files = generated_files(&manifest, manifest_path, &mapping)?;
    write_generated_files(out_dir, &files)?;
    Ok(manifest)
}

fn retain_indexed_result_types(mapping: &mut DomModuleMapping) {
    let nominal_types: BTreeMap<_, _> = mapping
        .modules
        .iter()
        .filter(|module| module.alias_target.is_none())
        .map(|module| (module.module_path.as_str(), module.type_params.len()))
        .collect();
    mapping.indexed_receiver_lookups.retain_mut(|lookup| {
        if lookup.result_cases.is_empty() {
            return true;
        }
        lookup.result_cases.retain(|case| {
            nominal_types.get(case.input.as_str()) == Some(&case.input_arity)
                && nominal_types.get(case.output.as_str()) == Some(&case.output_arguments.len())
        });
        !lookup.result_cases.is_empty()
    });
}

/// A declaration with trailing optional parameters admits shorter native calls.
/// Give each arity its own adapter so explicit `None` remains JS `undefined`,
/// while omitted arguments never reach the receiver.
fn expand_optional_receiver_methods(mapping: &mut DomModuleMapping) {
    use super::ts_parser_adapter::TsCallKind;

    for module in &mut mapping.modules {
        let mut names = module
            .members
            .iter()
            .map(|member| match member {
                DomMemberPlan::Method(method) => method.terlan_name.clone(),
                DomMemberPlan::Property(property) => property.terlan_name.clone(),
            })
            .collect::<BTreeSet<_>>();
        let mut shortened = Vec::new();
        let mut aliases = BTreeMap::new();
        for member in &module.members {
            let DomMemberPlan::Method(method) = member else {
                continue;
            };
            let supports_omission = matches!(
                method.call_kind,
                TsCallKind::Method | TsCallKind::GuardedCall | TsCallKind::UnionCall
            ) || (method.call_kind == TsCallKind::Call
                && !method.raw_value_bounds.is_empty());
            if !supports_omission
                || method.optional
                || method.explicit_receiver.is_some()
                || method.application.is_some()
            {
                continue;
            }
            let required = if method.takes_optional_record() {
                // The base overload supplies the call with the record slot omitted.
                2
            } else if method.omittable_record.is_some() {
                1
            } else if method.payload_bound.is_some() {
                method.params.len() - 1
            } else {
                method
                    .params
                    .iter()
                    .rposition(|parameter| !parameter.optional || parameter.rest)
                    .map_or(0, |index| index + 1)
            };
            for arity in (required..method.params.len()).rev() {
                if module.members.iter().any(|member| {
                    matches!(member, DomMemberPlan::Method(other)
                    if other.call_kind == method.call_kind
                        && other.js_name == method.js_name
                        && other.fixed_key == method.fixed_key
                        && other.fixed_key_prefix == method.fixed_key_prefix
                        && other.params.len() == arity)
                }) {
                    continue;
                }
                let omitted = method.params[arity..]
                    .iter()
                    .map(|parameter| parameter.terlan_name.as_str())
                    .collect::<Vec<_>>()
                    .join("_and_");
                let base = format!("{}_without_{omitted}", method.terlan_name);
                let mut name = base.clone();
                for suffix in 2.. {
                    if names.insert(name.clone()) {
                        break;
                    }
                    name = format!("{base}_{suffix}");
                }
                let mut adapter = method.clone();
                adapter.terlan_name = name;
                adapter.params.truncate(arity);
                if let Some(payload) = &mut adapter.payload_bound {
                    payload.omitted = true;
                }
                if adapter.fixed_key.is_none() {
                    aliases.insert(adapter.terlan_name.clone(), method.terlan_name.clone());
                }
                shortened.push(DomMemberPlan::Method(adapter));
            }
        }
        module.members.extend(shortened);
        if !aliases.is_empty() {
            mapping
                .receiver_method_aliases
                .entry(module.module_path.clone())
                .or_default()
                .extend(aliases);
        }
    }
}

/// Parses all TypeScript declaration inputs from a validated manifest.
///
/// Inputs:
/// - `repo_root`: repository root used to resolve manifest input paths.
/// - `manifest`: validated TypeScript input manifest.
///
/// Output:
/// - `Ok(TsDeclarationFile)` containing all parsed declarations.
/// - `Err(String)` when an input cannot be read or parsed.
///
/// Transformation:
/// - Reads each pinned declaration input and appends its parsed declarations in
///   manifest order.
fn parse_manifest_inputs(
    repo_root: &Path,
    manifest: &TsInputManifest,
) -> Result<TsDeclarationFile, String> {
    let mut files = Vec::new();
    for input in &manifest.inputs {
        let relative_path = safe_repo_relative_path(&input.path)?;
        let input_path = repo_root.join(relative_path);
        let source = fs::read_to_string(&input_path).map_err(|err| {
            format!(
                "ts_bindgen.read_input_failed: `{}`: {err}",
                input_path.display()
            )
        })?;
        let parsed = parse_ts_declaration_file(&source).map_err(|err| {
            format!(
                "{}: `{}`: {}",
                err.reason,
                input_path.display(),
                err.message
            )
        })?;
        files.push((input.namespace.as_str(), parsed));
    }
    if manifest.generator.profile == "typescript-standard-js-dom" {
        standard_record_aliases::project(&mut files);
        standard_alias_defaults::project(&mut files);
    }
    let mut declarations = Vec::new();
    for (namespace, mut parsed) in files {
        parsed.restrict_to_dom_types();
        declarations.extend(
            parsed
                .declarations
                .into_iter()
                .map(|declaration| declaration_with_namespace(declaration, namespace)),
        );
    }
    Ok(TsDeclarationFile {
        declarations,
        module_specifiers: Default::default(),
        method_applications: Vec::new(),
        method_programs: Default::default(),
        primitive_literals: Vec::new(),
        indexed_receiver_lookups: Vec::new(),
        type_programs: Default::default(),
        computed_aliases: Default::default(),
    })
}

/// Applies a manifest namespace to one parsed TypeScript declaration.
///
/// Inputs:
/// - `declaration`: parsed declaration without repository namespace metadata.
/// - `namespace`: manifest-owned Terlan namespace for the input file.
///
/// Output:
/// - Declaration carrying the namespace used for generated module paths.
///
/// Transformation:
/// - Keeps Oxc parsing independent from repository layout while allowing one
///   manifest to generate both `std.js.*` and `std.js.Dom.*` surfaces.
fn declaration_with_namespace(declaration: TsDeclaration, namespace: &str) -> TsDeclaration {
    match declaration {
        TsDeclaration::Interface(mut interface) => {
            interface.namespace = qualified_input_namespace(namespace, &interface.namespace);
            TsDeclaration::Interface(interface)
        }
        TsDeclaration::TypeAlias(mut alias) => {
            alias.namespace = qualified_input_namespace(namespace, &alias.namespace);
            TsDeclaration::TypeAlias(alias)
        }
        TsDeclaration::Unsupported(mut unsupported) => {
            unsupported.source = format!("{namespace}.{}", unsupported.source);
            TsDeclaration::Unsupported(unsupported)
        }
    }
}

/// Combines manifest namespace and source-local namespace metadata.
///
/// Inputs:
/// - `manifest_namespace`: namespace declared by the TypeScript input manifest.
/// - `source_namespace`: namespace found inside the `.d.ts` source.
///
/// Output:
/// - Manifest namespace alone for top-level declarations, or both namespaces
///   joined for nested TypeScript namespace declarations.
///
/// Transformation:
/// - Preserves nested TypeScript namespaces under the package namespace
///   instead of flattening or overwriting them.
fn qualified_input_namespace(manifest_namespace: &str, source_namespace: &str) -> String {
    match (manifest_namespace.is_empty(), source_namespace.is_empty()) {
        (true, true) => String::new(),
        (true, false) => source_namespace.to_string(),
        (false, true) => manifest_namespace.to_string(),
        (false, false) => format!("{manifest_namespace}.{source_namespace}"),
    }
}

/// Builds all generated files for a DOM module mapping.
///
/// Inputs:
/// - `manifest`: validated TypeScript input manifest.
/// - `manifest_path`: user-supplied manifest path used for provenance.
/// - `mapping`: DOM module mapping result.
///
/// Output:
/// - `Ok(Vec<GeneratedBindingFile>)` with source, summary, test, and binding
///   manifest files.
/// - `Err(String)` when JSON manifest rendering fails.
///
/// Transformation:
/// - Renders deterministic text files from module plans without touching the
///   filesystem.
fn generated_files(
    manifest: &TsInputManifest,
    manifest_path: &Path,
    mapping: &DomModuleMapping,
) -> Result<Vec<GeneratedBindingFile>, String> {
    let mut files = Vec::new();
    let worker_count = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .min(mapping.modules.len().max(1));
    let chunk_size = mapping.modules.len().div_ceil(worker_count).max(1);
    let rendered = std::thread::scope(|scope| {
        let workers = mapping
            .modules
            .chunks(chunk_size)
            .map(|modules| {
                scope.spawn(move || {
                    modules
                        .iter()
                        .map(|module| {
                            let source = canonicalize(
                                &module.source_path,
                                render_module_source(module, manifest, manifest_path),
                            )?;
                            let summary = render_module_summary(module, manifest, manifest_path);
                            let test = canonicalize(
                                &module.test_path,
                                render_module_test(module, manifest, manifest_path),
                            )?;
                            let mut files = vec![GeneratedBindingFile {
                                path: module.source_path.clone(),
                                contents: source.clone(),
                            }];
                            if manifest.emit_interfaces != Some(false) {
                                files.push(GeneratedBindingFile {
                                    path: module.interface_path.clone(),
                                    contents: canonicalize(
                                        &module.interface_path,
                                        render_module_interface(module, manifest, manifest_path),
                                    )?,
                                });
                            }
                            files.extend([
                                GeneratedBindingFile {
                                    path: module.summary_path.clone(),
                                    contents: summary.clone(),
                                },
                                GeneratedBindingFile {
                                    path: format!("{}.deps", module.summary_path),
                                    contents: render_module_summary_deps(
                                        module, &source, &summary,
                                    )?,
                                },
                                GeneratedBindingFile {
                                    path: module.test_path.clone(),
                                    contents: test,
                                },
                            ]);
                            Ok(files)
                        })
                        .collect::<Result<Vec<_>, String>>()
                })
            })
            .collect::<Vec<_>>();
        let mut rendered = Vec::with_capacity(mapping.modules.len());
        for worker in workers {
            let batch = match worker.join() {
                Ok(batch) => batch?,
                Err(payload) => std::panic::resume_unwind(payload),
            };
            rendered.extend(batch);
        }
        Ok::<_, String>(rendered)
    })?;
    for module_files in rendered {
        files.extend(module_files);
    }
    let generated_file_hashes = generated_file_hashes(&files)?;
    files.push(GeneratedBindingFile {
        path: "std/js/manifests/std_js_bindings.json".to_string(),
        contents: render_binding_manifest(
            manifest,
            manifest_path,
            mapping,
            &generated_file_hashes,
        )?,
    });
    files.push(GeneratedBindingFile {
        path: "std/js/manifests/std_js_skipped.json".to_string(),
        contents: render_skipped_manifest(manifest, manifest_path, mapping)?,
    });
    Ok(files)
}

/// Computes stable content hashes for generated binding files.
///
/// Inputs:
/// - `files`: generated files rendered before manifest emission.
///
/// Output:
/// - One hash row per generated non-manifest file.
///
/// Transformation:
/// - Sorts by path so JSON output is deterministic even if generation order
///   changes later.
fn generated_file_hashes(
    files: &[GeneratedBindingFile],
) -> Result<Vec<GeneratedBindingFileHash>, String> {
    let mut hashes_by_path = BTreeMap::new();
    for file in files.iter().filter(|file| {
        !file.path.starts_with("std/js/manifests/") && !file.path.ends_with(".typi.deps")
    }) {
        let sha256 = sha256_hex(file.contents.as_bytes());
        if let Some(existing) = hashes_by_path.get(&file.path) {
            if existing != &sha256 {
                return Err(format!(
                    "ts_bindgen.generated_file_hash_conflict: `{}` was rendered with different contents",
                    file.path
                ));
            }
            continue;
        }
        hashes_by_path.insert(file.path.clone(), sha256);
    }
    Ok(hashes_by_path
        .into_iter()
        .map(|(path, sha256)| GeneratedBindingFileHash { path, sha256 })
        .collect())
}

/// Renders generated summary dependency metadata for one module.
///
/// Inputs:
/// - `module`: generated module plan.
/// - `source`: generated source text.
/// - `summary`: generated summary text.
///
/// Output:
/// - Encoded `.typi.deps` manifest text.
///
/// Transformation:
/// - Produces the cache metadata required by std summary inventory checks
///   without running generated TypeScript bindings back through the full
///   compiler pipeline.
fn render_module_summary_deps(
    module: &DomModulePlan,
    source: &str,
    summary: &str,
) -> Result<String, String> {
    let syntax_contract_identity = current_syntax_contract_identity()?;
    Ok(DependencyManifest {
        module: module.module_path.clone(),
        syntax_contract_identity,
        source_hash: fingerprint(source.as_bytes()),
        interface_hash: fingerprint(summary.as_bytes()),
        interface_doc_hash: fingerprint(summary.as_bytes()),
        dependencies: Vec::new(),
    }
    .encode())
}

/// Renders generated Terlan source for one DOM module.
///
/// Inputs:
/// - `module`: planned DOM module.
/// - `manifest`: validated input manifest.
/// - `manifest_path`: user-supplied manifest path used for provenance.
///
/// Output:
/// - Generated `.terl` source text.
///
/// Transformation:
/// - Emits a deterministic generated header, module declaration, opaque default
///   type or type alias, and receiver signatures for planned members.
fn render_module_source(
    module: &DomModulePlan,
    manifest: &TsInputManifest,
    manifest_path: &Path,
) -> String {
    render_module_contract(module, manifest, manifest_path, "source", true)
}

/// Renders generated interface text for one DOM module.
fn render_module_interface(
    module: &DomModulePlan,
    manifest: &TsInputManifest,
    manifest_path: &Path,
) -> String {
    render_module_contract(module, manifest, manifest_path, "interface", false)
}

/// Renders generated summary text for one DOM module.
///
/// Inputs:
/// - `module`: planned DOM module.
/// - `manifest`: validated input manifest.
/// - `manifest_path`: user-supplied manifest path used for provenance.
///
/// Output:
/// - Generated `.typi` summary text.
///
/// Transformation:
/// - Reuses the generated interface contract so import/typecheck wiring can
///   converge on the normal summary format in later gates.
fn render_module_summary(
    module: &DomModulePlan,
    manifest: &TsInputManifest,
    manifest_path: &Path,
) -> String {
    render_module_contract(module, manifest, manifest_path, "summary", false)
}

/// Renders the shared generated contract text for one module.
///
/// Inputs:
/// - `module`: planned DOM module.
/// - `manifest`: validated input manifest.
/// - `manifest_path`: user-supplied manifest path used for provenance.
/// - `kind`: generated artifact kind label.
/// - `include_bodies`: whether declarations need source bodies.
///
/// Output:
/// - Terlan contract text for source, interface, or summary output.
///
/// Transformation:
/// - Converts mapped module members into receiver-style declarations, adding
///   `native` placeholder bodies only for `.terl` source artifacts.
fn render_module_contract(
    module: &DomModulePlan,
    manifest: &TsInputManifest,
    manifest_path: &Path,
    kind: &str,
    include_bodies: bool,
) -> String {
    let mut output = render_module_header(module, manifest, manifest_path, kind);
    output.push_str(&format!("module {}.\n\n", module.module_path));
    if let Some(doc) = &module.doc {
        output.push_str(&render_doc_block(doc));
    }
    if !module.is_esm_module() {
        output.push_str(&render_type_declaration(module));
    }
    for member in &module.members {
        output.push('\n');
        output.push_str(&render_member(module, member, include_bodies));
    }
    if let Some(methods) = module.callback_members() {
        let mut target = "binding_target".to_string();
        while methods.iter().any(|method| method.terlan_name == target) {
            target.push('_');
        }
        let parameters = methods
            .iter()
            .map(|method| {
                let arguments = method
                    .params
                    .iter()
                    .map(|parameter| parameter.terlan_type.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "{}: ({arguments}) -> {}",
                    method.terlan_name, method.return_type
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        output.push('\n');
        output.push_str(&render_signature(
            format!(
            "pub with_members[BindingTarget]({target}: BindingTarget, {parameters}): BindingTarget"
        ),
            include_bodies,
        ));
    }
    if manifest.generator.profile == "typescript-declarations" {
        for operation in super::ts_record_helpers::operations(module) {
            output.push('\n');
            output.push_str(&operation.source(include_bodies));
        }
    }
    output
}

/// Renders the generated module's primary type declaration.
///
/// Inputs:
/// - `module`: generated TypeScript binding module plan.
///
/// Output:
/// - Terlan opaque type declaration for interfaces or `pub type` alias for
///   TypeScript aliases.
///
/// Transformation:
/// - Keeps namespace type aliases first-class so real declaration files such as
///   nested TypeScript namespaces can be generated and checked.
fn render_type_declaration(module: &DomModulePlan) -> String {
    let type_name = render_type_declaration_name(module);
    match &module.alias_target {
        Some(alias_target) => format!("pub type {type_name} =\n    {alias_target}.\n"),
        None => format!("pub opaque type {type_name}.\n"),
    }
}

/// Renders the generated ownership header for one module artifact.
///
/// Inputs:
/// - `manifest`: validated input manifest.
///
/// Output:
/// - Header text ending with one blank line.
///
/// Transformation:
/// - Marks generated files without duplicating source provenance that already
///   lives in checked manifests and summary manifests.
fn render_module_header(
    module: &DomModulePlan,
    manifest: &TsInputManifest,
    manifest_path: &Path,
    kind: &str,
) -> String {
    let mut output = String::new();
    output.push_str("/**\n");
    output.push_str(" * @generated true\n");
    output.push_str(" * @do-not-edit true\n");
    output.push_str(&format!(" * @generator {}\n", manifest.generator.name));
    output.push_str(&format!(
        " * @generator-version {}\n",
        manifest.generator.version
    ));
    output.push_str(&format!(
        " * @generator-profile {}\n",
        manifest.generator.profile
    ));
    output.push_str(&format!(" * @artifact-kind {kind}\n"));
    output.push_str(&format!(" * @input-manifest {}\n", manifest_path.display()));
    output.push_str(&format!(
        " * @source-package {}@{}\n",
        manifest.source_package.name, manifest.source_package.version
    ));
    output.push_str(&format!(
        " * @source-input {}\n",
        manifest
            .inputs
            .iter()
            .map(|input| input.path.as_str())
            .collect::<Vec<_>>()
            .join(",")
    ));
    if let Some(entry) = manifest
        .module_exports
        .iter()
        .find(|entry| entry.module == module.module_path)
    {
        output.push_str(&format!(" * @source-module {}\n", entry.specifier));
    } else {
        output.push_str(&format!(
            " * @source-interface {}\n",
            module.source_interface
        ));
    }
    output.push_str(" */\n\n");
    output
}

/// Renders one DOM module member declaration.
///
/// Inputs:
/// - `module`: containing DOM module plan.
/// - `member`: planned DOM member.
///
/// Output:
/// - Terlan receiver declaration text.
///
/// Transformation:
/// - Dispatches property and method members to their declaration renderers.
fn render_member(module: &DomModulePlan, member: &DomMemberPlan, include_body: bool) -> String {
    match member {
        DomMemberPlan::Property(property) => render_property(module, property, include_body),
        DomMemberPlan::Method(method) => render_method(module, method, include_body),
    }
}

/// Renders one DOM property as a receiver getter declaration.
///
/// Inputs:
/// - `module`: containing DOM module plan.
/// - `property`: planned DOM property.
///
/// Output:
/// - Terlan receiver declaration text.
///
/// Transformation:
/// - Represents properties as receiver getters for the first generated DOM
///   surface, preserving mutating setters for later gates.
fn render_property(
    module: &DomModulePlan,
    property: &DomPropertyPlan,
    include_body: bool,
) -> String {
    let mut output = String::new();
    if let Some(doc) = &property.doc {
        output.push_str(&render_doc_block(doc));
    }
    let (generics, constraints) = property.field_projection.as_ref().map_or_else(
        || (String::new(), String::new()),
        |projection| {
            (
                format!("[{}]", projection.generic_declarations().join(", ")),
                projection.constraint_list(),
            )
        },
    );
    let signature = format!(
        "pub (receiver: {}) {}{generics}(){constraints}: {}",
        render_type_reference_name(module),
        property.terlan_name,
        return_annotation(&property.terlan_type)
    );
    output.push_str(&render_signature(signature, include_body));
    output
}

/// Renders one DOM method as a receiver method declaration.
///
/// Inputs:
/// - `module`: containing DOM module plan.
/// - `method`: planned DOM method.
///
/// Output:
/// - Terlan receiver declaration text.
///
/// Transformation:
/// - Emits normalized Terlan parameter names while retaining original JS names
///   in the module plan for later backend lowering.
fn render_method(module: &DomModulePlan, method: &DomMethodPlan, include_body: bool) -> String {
    let mut output = String::new();
    if let Some(doc) = &method.doc {
        output.push_str(&render_doc_block(doc));
    }
    let mut receiver = "receiver".to_string();
    while method
        .params
        .iter()
        .any(|parameter| parameter.terlan_name == receiver)
    {
        receiver.push('_');
    }
    let mut parameters = render_params(&method.params);
    let receiver = if let Some(ty) = &method.explicit_receiver {
        if parameters.is_empty() {
            parameters = format!("{receiver}: {ty}");
        } else {
            parameters = format!("{receiver}: {ty}, {parameters}");
        }
        String::new()
    } else if method.has_receiver() {
        format!("({receiver}: {}) ", render_type_reference_name(module))
    } else {
        String::new()
    };
    let mut generics = if method.has_receiver() {
        Vec::new()
    } else {
        module.type_params.clone()
    };
    generics.extend(method.generic_declarations());
    let signature = format!(
        "pub {receiver}{}({}){}: {}",
        if generics.is_empty() {
            method.terlan_name.clone()
        } else {
            format!("{}[{}]", method.terlan_name, generics.join(", "))
        },
        parameters,
        method.constraint_list(&render_type_reference_name(module)),
        return_annotation(&method.return_type)
    );
    output.push_str(&render_signature(signature, include_body));
    output
}

fn return_annotation(ty: &str) -> String {
    if ty.starts_with('(') && ty.contains(" -> ") {
        format!("({ty})")
    } else {
        ty.to_owned()
    }
}

/// Renders TypeScript-sourced documentation as a Terlan doc block.
///
/// Inputs:
/// - `doc`: normalized JSDoc body without comment delimiters.
///
/// Output:
/// - Terlan block documentation ending with one blank line.
///
/// Transformation:
/// - Re-wraps TypeScript documentation in Terlan's block-comment style while
///   preserving `@param`, `@returns`, and free-form text lines.
fn render_doc_block(doc: &str) -> String {
    let mut output = String::new();
    output.push_str("/**\n");
    for line in doc.lines() {
        if line.is_empty() {
            output.push_str(" *\n");
        } else {
            output.push_str(" * ");
            output.push_str(&line.replace("/**", "/ **").replace("*/", "* /"));
            output.push('\n');
        }
    }
    output.push_str(" */\n");
    output
}

/// Renders a generated type declaration name.
///
/// Inputs:
/// - `module`: generated DOM module plan.
///
/// Output:
/// - Type name with Terlan type parameters when the source interface is
///   generic.
///
/// Transformation:
/// - Converts TypeScript angle-bracket interface parameters into Terlan's
///   bracketed type parameter syntax.
fn render_type_declaration_name(module: &DomModulePlan) -> String {
    if let [DomMemberPlan::Method(pack)] = module.members.as_slice() {
        if pack.call_kind == super::ts_parser_adapter::TsCallKind::TuplePack {
            // The opaque tuple exposes construction only. A parameter used
            // exclusively as a whole slot can widen with that slot's value.
            let parameters = module
                .type_params
                .iter()
                .map(|name| {
                    let direct_slot = pack.params.iter().any(|param| param.terlan_type == *name);
                    let nested_use = pack.params.iter().any(|param| {
                        param.terlan_type != *name
                            && param
                                .terlan_type
                                .split(|character: char| {
                                    !character.is_ascii_alphanumeric()
                                        && character != '_'
                                        && character != '.'
                                })
                                .any(|token| token == name)
                    });
                    if direct_slot && !nested_use {
                        format!("+{name}")
                    } else {
                        name.clone()
                    }
                })
                .collect::<Vec<_>>();
            return render_type_name(&module.type_name, &parameters);
        }
    }
    if module.type_constraints.iter().any(Option::is_some) {
        let parameters = module
            .type_params
            .iter()
            .enumerate()
            .map(|(index, name)| {
                match module.type_constraints.get(index).and_then(Option::as_ref) {
                    Some(bound) => format!("{name} => {bound}"),
                    None => name.clone(),
                }
            })
            .collect::<Vec<_>>();
        return render_type_name(&module.type_name, &parameters);
    }
    render_type_name(&module.type_name, &module.type_params)
}

/// Renders a generated type reference name.
///
/// Inputs:
/// - `module`: generated DOM module plan.
///
/// Output:
/// - Receiver type reference using the same type parameter names as the
///   generated type declaration.
///
/// Transformation:
/// - Keeps generated receiver methods generic whenever their source interface
///   is generic.
fn render_type_reference_name(module: &DomModulePlan) -> String {
    render_type_name(&module.type_name, &module.type_params)
}

/// Renders a Terlan type name with optional type parameters.
///
/// Inputs:
/// - `name`: base type name.
/// - `type_params`: source type parameter names.
///
/// Output:
/// - `Name` for non-generic types or `Name[T, U]` for generic types.
///
/// Transformation:
/// - Applies Terlan generic syntax without interpreting TypeScript constraints
///   or defaults.
pub(super) fn render_type_name(name: &str, type_params: &[String]) -> String {
    let normalized_name = terlan_type_name(name);
    if type_params.is_empty() {
        normalized_name
    } else {
        format!("{normalized_name}[{}]", type_params.join(", "))
    }
}

/// Renders a signature as either a source body or declaration.
///
/// Inputs:
/// - `signature`: function signature without trailing punctuation.
/// - `include_body`: whether to emit a `native` placeholder body.
///
/// Output:
/// - Complete Terlan declaration text.
///
/// Transformation:
/// - Keeps interface/summary artifacts declaration-only while making generated
///   `.terl` source parseable by adding the required arrow body.
fn render_signature(signature: String, include_body: bool) -> String {
    if include_body {
        format!("{signature} ->\n    native.\n")
    } else {
        format!("{signature}.\n")
    }
}

/// Renders method parameters.
///
/// Inputs:
/// - `params`: planned DOM parameters.
///
/// Output:
/// - Comma-separated Terlan parameter list.
///
/// Transformation:
/// - Converts parameter plans into `name: Type` text.
fn render_params(params: &[DomParamPlan]) -> String {
    params
        .iter()
        .map(|param| format!("{}: {}", param.terlan_name, render_param_type(param)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Optional JavaScript arguments have an explicit absence value in Terlan.
fn render_param_type(param: &DomParamPlan) -> String {
    if param.optional {
        format!("std.core.Option[{}]", param.terlan_type)
    } else {
        param.terlan_type.clone()
    }
}

/// Writes generated files into an empty output directory.
///
/// Inputs:
/// - `out_dir`: destination directory.
/// - `files`: generated file list.
///
/// Output:
/// - `Ok(())` when all files are written.
/// - `Err(String)` when the output directory is non-empty or writing fails.
///
/// Transformation:
/// - Refuses to overwrite existing output and materializes parent directories
///   for every generated file.
fn write_generated_files(out_dir: &Path, files: &[GeneratedBindingFile]) -> Result<(), String> {
    ensure_empty_output_dir(out_dir)?;
    for file in files {
        let path = out_dir.join(&file.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                format!("failed to create directory `{}`: {err}", parent.display())
            })?;
        }
        fs::write(&path, &file.contents)
            .map_err(|err| format!("failed to write generated file `{}`: {err}", path.display()))?;
    }
    Ok(())
}

/// Ensures an output directory exists and is empty.
///
/// Inputs:
/// - `out_dir`: destination directory.
///
/// Output:
/// - `Ok(())` when the directory exists and contains no entries.
/// - `Err(String)` when an existing directory is non-empty or filesystem
///   inspection fails.
///
/// Transformation:
/// - Creates missing output directories and refuses to overwrite existing
///   generated artifacts.
fn ensure_empty_output_dir(out_dir: &Path) -> Result<(), String> {
    if out_dir.exists() {
        let mut entries = fs::read_dir(out_dir).map_err(|err| {
            format!(
                "failed to read output directory `{}`: {err}",
                out_dir.display()
            )
        })?;
        if entries
            .next()
            .transpose()
            .map_err(|err| {
                format!(
                    "failed to inspect output directory `{}`: {err}",
                    out_dir.display()
                )
            })?
            .is_some()
        {
            return Err(format!(
                "refusing to generate into non-empty output directory `{}`",
                out_dir.display()
            ));
        }
    } else {
        fs::create_dir_all(out_dir).map_err(|err| {
            format!(
                "failed to create output directory `{}`: {err}",
                out_dir.display()
            )
        })?;
    }
    Ok(())
}
