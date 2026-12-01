use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::json;

use super::ts_dom_module_mapping::{
    DomMemberPlan, DomModuleMapping, DomSkippedDeclaration, MethodApplicationPlan,
};
use super::ts_generated_artifact::GeneratedBindingFileHash;
use super::ts_input_manifest::TsInputManifest;
use super::ts_parser_adapter::TsCallKind;
use crate::support::js_binding_registry::{BindingLiteral, BindingShape};
use crate::terlan_typeck::{core_type_from_text, CoreType};

/// Renders the generated binding manifest.
pub(super) fn render_binding_manifest(
    manifest: &TsInputManifest,
    manifest_path: &Path,
    mapping: &DomModuleMapping,
    generated_file_hashes: &[GeneratedBindingFileHash],
) -> Result<String, String> {
    let callable_aliases = if manifest.generator.profile == "typescript-declarations" {
        callable_aliases(mapping)
    } else {
        BTreeMap::new()
    };
    let conditional_methods = conditional_indexed_methods(mapping);
    let outputs = mapping
        .modules
        .iter()
        .map(|module| {
            let mut members = module.members.iter().map(|member| match member {
                DomMemberPlan::Property(property) => {
                    let mut entry = json!({
                        "name": property.terlan_name, "js_name": property.js_name,
                        "kind": "property", "return_type": property.terlan_type, "arity": 1,
                        "undefined_only": property.undefined_only,
                    });
                    if let Some(projection) = &property.field_projection {
                        entry["type_parameters"] = json!(projection.type_parameters());
                    }
                    entry
                },
                DomMemberPlan::Method(method) => {
                    let mut entry = json!({
                        "type_parameters": if method.has_receiver() || method.call_kind.is_module_export() { &method.type_params } else { &module.type_params },
                        "name": method.terlan_name,
                        "js_name": if method.call_kind.is_module_export() || matches!(method.call_kind, TsCallKind::Method | TsCallKind::Predicate { .. } | TsCallKind::Index { .. } | TsCallKind::IndexSet | TsCallKind::RecordKeyNarrow | TsCallKind::PrimitiveNarrow) { &method.js_name } else { "" },
                        "kind": match method.call_kind {
                            TsCallKind::Method | TsCallKind::Predicate { .. } => "method",
                            TsCallKind::ModuleFunction => "module_function",
                            TsCallKind::ModuleValue => "module_value",
                            TsCallKind::Call => "call",
                            TsCallKind::GuardedCall => "guarded_call",
                            TsCallKind::NonconstructibleCall => "nonconstructible_call",
                            TsCallKind::UnionCall => "union_call",
                            TsCallKind::Construct => "construct",
                            TsCallKind::ClassConstruct => "class_construct",
                            TsCallKind::Index { .. } => "index",
                            TsCallKind::IndexSet => "index_set",
                            TsCallKind::TuplePack => "tuple_pack",
                            TsCallKind::RecordEntries => "record_entries",
                            TsCallKind::ReceiverFactory { returns_void: false, variadic: false } => "receiver_function",
                            TsCallKind::ReceiverFactory { returns_void: true, variadic: false } => "receiver_procedure",
                            TsCallKind::ReceiverFactory { returns_void: false, variadic: true } => "receiver_variadic_function",
                            TsCallKind::ReceiverFactory { returns_void: true, variadic: true } => "receiver_variadic_procedure",
                            TsCallKind::ReceiverCall { variadic: false } => "receiver_call",
                            TsCallKind::ReceiverCall { variadic: true } => "receiver_variadic_call",
                            TsCallKind::RecordNarrow => "record_narrow",
                            TsCallKind::RecordKeyNarrow => "record_key_narrow",
                            TsCallKind::StringNarrow => "string_narrow",
                            TsCallKind::PrimitiveNarrow => "primitive_narrow",
                            TsCallKind::ArrayNarrow => "array_narrow",
                            TsCallKind::Identity => "identity",
                        },
                        "return_type": method.return_type, "arity": method.params.len() + usize::from(method.has_receiver()),
                    "undefined_only": method.undefined_only,
                    "parameters": method.params.iter().map(|parameter| {
                        let mut plan = json!({
                            "optional": parameter.optional, "rest": parameter.rest, "type": parameter.terlan_type,
                        });
                        if parameter.skip_inference {
                            plan["skip_inference"] = true.into();
                        }
                        plan
                    }).collect::<Vec<_>>(),
                    });
                    if method.call_kind.is_module_export() {
                        entry["js_module"] = json!(mapping.module_specifiers[&module.module_path]);
                    }
                    if method.partial {
                        entry["partial"] = json!(true);
                    }
                    if method.payload_bound.as_ref().is_some_and(|payload| !payload.omitted) {
                        entry["conditionally_omittable_payload"] = json!(true);
                    }
                    if method.omittable_record.is_some() && method.params.len() > 1 {
                        entry["conditionally_omittable_record"] = json!(1);
                    }
                    if method.optional
                        && matches!(method.call_kind, TsCallKind::Method | TsCallKind::Predicate { .. })
                        && method.return_type.starts_with("std.core.Option[")
                    {
                        entry["optional_method"] = json!(true);
                    }
                    if let Some(receiver) = &method.explicit_receiver {
                        entry["receiver_type"] = json!(receiver);
                    }
                    if let Some(key) = &method.fixed_key {
                        if !method.fixed_key_prefix.is_empty() {
                            entry["fixed_key_prefix"] = json!(method.fixed_key_prefix);
                        }
                        entry["fixed_key"] = json!(key);
                    }
                    if let Some(original) = mapping.receiver_method_aliases
                        .get(&module.module_path)
                        .and_then(|aliases| aliases.get(&method.terlan_name)) {
                        entry["receiver_alias_of"] = json!(original);
                    }
                    if let Some(original) = mapping.receiver_method_overloads
                        .get(&module.module_path)
                        .and_then(|overloads| overloads.get(&method.terlan_name)) {
                        entry["receiver_overload_of"] = json!(original);
                    }
                    if let Some(template) = &method.index_template {
                        entry["index_template"] = json!(template);
                    }
                    if let Some(guard) = &method.record_guard {
                        entry["record_guard"] = json!(guard);
                    }
                    if let Some(templates) = &method.string_templates {
                        entry["string_templates"] = json!(templates);
                    }
                    if let TsCallKind::Predicate { subject } = method.call_kind {
                        entry["predicate_subject"] = json!(subject);
                    }
                    if method.type_constraints.iter().any(Option::is_some) {
                        entry["type_constraints"] = json!(method.type_constraints);
                    }
                    if !method.callable_bounds.is_empty() {
                        entry["callable_bounds"] = json!(method.callable_bounds);
                    }
                    if !method.record_bounds.is_empty() {
                        entry["record_bounds"] = json!(method.record_bounds);
                    }
                    if !method.property_key_bounds.is_empty() {
                        entry["property_key_bounds"] = json!(method.property_key_bounds);
                    }
                    if !method.object_bounds.is_empty() {
                        entry["object_bounds"] = json!(method.object_bounds);
                    }
                    match &method.application {
                        Some(MethodApplicationPlan::Open { operation, argument }) => {
                            entry["type_application"] = json!(operation);
                            if *argument == crate::support::js_binding_registry::MethodApplicationArgument::Type {
                                entry["application_argument"] = json!(argument);
                            }
                        }
                        Some(MethodApplicationPlan::Specialization { operation }) => {
                            entry["specializes"] = json!(operation);
                        }
                        None => {}
                    }
                    entry
                },
            }).collect::<Vec<_>>();
            if let Some(methods) = module.callback_members() {
                members.push(json!({
                    "name": "with_members", "js_name": "", "kind": "mixin",
                    "return_type": "BindingTarget", "arity": methods.len() + 1,
                    "js_names": methods.iter().map(|method| &method.js_name).collect::<Vec<_>>(),
                    "parameters": methods.iter().map(|method| json!({
                        "optional": false, "type": format!("({}) -> {}",
                            method.params.iter().map(|parameter| parameter.terlan_type.as_str()).collect::<Vec<_>>().join(", "), method.return_type),
                    })).collect::<Vec<_>>(),
                }));
            }
            if manifest.generator.profile == "typescript-declarations" {
                members.extend(super::ts_record_helpers::operations(module).into_iter().map(|operation| operation.manifest()));
            }
            let mut output = json!({
                "module": module.module_path,
                "typescript_type": if manifest.generator.profile == "typescript-declarations"
                    && !module.is_esm_module()
                    && manifest.inputs.len() == 1 && !module.source_interface.contains('.') {
                    Some(json!({"source": manifest.inputs[0].path, "name": module.source_interface}))
                } else { None },
                "source": module.source_path,
                "interface": (manifest.emit_interfaces != Some(false))
                    .then_some(&module.interface_path),
                "summary": module.summary_path,
                "test": module.test_path,
                "members": members,
            });
            if let Some(requires_adapter) = callable_aliases.get(module.module_path.as_str()) {
                output["callable_alias"] = json!(true);
                if *requires_adapter {
                    output["callable_alias_requires_return_adapter"] = json!(true);
                }
            }
            if let Some(methods) = conditional_methods.get(module.module_path.as_str()) {
                output["conditional_indexed_methods"] = json!(methods);
            }
            if module.alias_target.is_none()
                && module.type_params.is_empty()
                && !module.record_variants.is_empty()
            {
                let literals = module.record_variants.iter().map(|variant| match &variant.shape {
                    Some(BindingShape::Literal(BindingLiteral::String(value))) if !variant.partial => {
                        Some(value.as_str())
                    }
                    _ => None,
                }).collect::<Option<BTreeSet<_>>>();
                if let Some(literals) = literals {
                    output["string_literal_domain"] = json!(literals);
                }
            }
            if manifest.generator.profile == "typescript-declarations" && module.object_type {
                output["object_type"] = json!(true);
            }
            if !module.host_parents.is_empty() {
                output["typescript_heritage"] = json!({
                    "parameters": module.type_params,
                    "parents": module.host_parents,
                });
            }
            if let Some(keys) = mapping.record_keys.get(&module.module_path) {
                output["typescript_record_keys"] = json!(keys);
            }
            if let Some(shape) = mapping.record_shapes.get(&module.module_path) {
                output["typescript_record_shape"] = json!(shape);
            }
            if let Some(shape) = mapping.dictionary_shapes.get(&module.module_path) {
                output["typescript_dictionary_shape"] = json!(shape);
            }
            if mapping.property_key_records.contains(&module.module_path) {
                output["typescript_property_key_record"] = json!(true);
            }
            if let Some(signature) = mapping.constructor_signatures.get(&module.module_path) {
                output["typescript_constructor_signature"] = json!(signature);
            }
            if let Some(program) = mapping.type_programs.get(&module.module_path) {
                output["typescript_type_program"] = serde_json::to_value(program)
                    .expect("validated TypeScript declaration program");
            }
            output
        })
        .collect::<Vec<_>>();
    let generated_files = generated_file_hashes
        .iter()
        .map(|file| {
            json!({
                "path": file.path,
                "sha256": file.sha256,
            })
        })
        .collect::<Vec<_>>();
    let skipped = skipped_manifest_entries(&mapping.skipped);
    let inputs = manifest
        .inputs
        .iter()
        .map(|input| {
            json!({
                "package": manifest.source_package.name,
                "package_version": manifest.source_package.version,
                "path": input.path,
                "sha256": input.sha256,
                "kind": input.kind,
                "namespace": input.namespace,
            })
        })
        .collect::<Vec<_>>();

    let mut manifest_json = json!({
        "schema": "terlan.std.js.bindings.v1",
        "generator": manifest.generator.name,
        "generator_version": manifest.generator.version,
        "generator_profile": manifest.generator.profile,
        "input_manifest": manifest_path.display().to_string(),
        "target_profile": manifest.target_profile,
        "coverage": {"complete": mapping.skipped.is_empty(), "skipped_declarations": mapping.skipped.len()},
        "inputs": inputs,
        "outputs": outputs,
        "generated_files": generated_files,
        "skipped_manifest": "std/js/manifests/std_js_skipped.json",
        "skipped": skipped,
    });
    if !mapping.method_applications.is_empty() {
        manifest_json["method_applications"] = json!(mapping.method_applications);
    }
    let mut method_programs: BTreeMap<_, _> = mapping
        .modules
        .iter()
        .flat_map(|module| &module.members)
        .filter_map(|member| {
            let DomMemberPlan::Method(method) = member else {
                return None;
            };
            let MethodApplicationPlan::Open { operation, .. } = method.application.as_ref()? else {
                return None;
            };
            Some((operation, mapping.method_programs.get(operation)?))
        })
        .collect();
    method_programs.extend(
        mapping
            .method_programs
            .iter()
            .filter(|(operation, program)| {
                let key_arity = program.key_arity();
                let Some((owner, name)) = operation.rsplit_once('.') else {
                    return false;
                };
                key_arity >= 2
                    && mapping.modules.iter().any(|module| {
                        module.module_path == owner
                            && module.members.iter().any(|member| {
                                matches!(member, DomMemberPlan::Method(method)
                    if method.js_name == name && method.fixed_key.is_some()
                        && method.fixed_key_prefix.len() + 1 == key_arity)
                            })
                    })
            }),
    );
    if !method_programs.is_empty() {
        manifest_json["typescript_method_programs"] = serde_json::to_value(method_programs)
            .map_err(|error| format!("ts_bindgen.unsupported_method_program: {error}"))?;
    }
    let literal_programs: BTreeMap<_, _> = mapping
        .type_programs
        .iter()
        .filter(|(name, _)| {
            let atom = serde_json::to_string(name).expect("serializable type program name");
            let prefix = format!("std.js.TypeScript.Evaluate[Atom[{atom}], ");
            mapping.modules.iter().any(|module| {
                module.members.iter().any(|member| {
                    matches!(member, DomMemberPlan::Method(method)
                if method.fixed_key.is_some() && method.return_type.starts_with(&prefix))
                })
            })
        })
        .collect();
    if !literal_programs.is_empty() {
        manifest_json["typescript_literal_method_programs"] =
            serde_json::to_value(literal_programs)
                .map_err(|error| format!("ts_bindgen.unsupported_method_program: {error}"))?;
    }
    if !mapping.indexed_receiver_lookups.is_empty() {
        manifest_json["indexed_receiver_lookups"] = json!(mapping.indexed_receiver_lookups);
    }
    let indexed_programs = mapping
        .indexed_receiver_lookups
        .iter()
        .filter_map(|rule| rule.result_program.as_deref())
        .map(|name| {
            let program = mapping.type_programs.get(name).ok_or_else(|| {
                format!("ts_bindgen.unsupported_method_program: missing indexed result {name}")
            })?;
            Ok((name, program))
        })
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    if !indexed_programs.is_empty() {
        manifest_json["typescript_indexed_result_programs"] =
            serde_json::to_value(indexed_programs)
                .map_err(|error| format!("ts_bindgen.unsupported_method_program: {error}"))?;
    }
    serde_json::to_string_pretty(&manifest_json)
        .map(|json| format!("{json}\n"))
        .map_err(|err| format!("ts_bindgen.binding_manifest_render_failed: {err}"))
}

fn conditional_indexed_methods(mapping: &DomModuleMapping) -> BTreeMap<&str, BTreeSet<&str>> {
    let mut methods = BTreeMap::<_, BTreeSet<_>>::new();
    for rule in &mapping.indexed_receiver_lookups {
        if rule.has_conditional_result() {
            methods
                .entry(rule.receiver.as_str())
                .or_default()
                .insert(rule.js_name.as_str());
        }
    }
    if methods.is_empty() {
        return methods;
    }
    let aliases: Vec<_> = mapping
        .modules
        .iter()
        .filter_map(|module| {
            let target = core_type_from_text(module.alias_target.as_deref()?)?;
            match target {
                CoreType::Named(target)
                | CoreType::Apply {
                    constructor: target,
                    ..
                } => Some((module.module_path.as_str(), target)),
                _ => None,
            }
        })
        .collect();
    loop {
        let previous = methods.len();
        for (alias, target) in &aliases {
            if let Some(inherited) = methods.get(target.as_str()).cloned() {
                methods.entry(alias).or_insert(inherited);
            }
        }
        if methods.len() == previous {
            return methods;
        }
    }
}

/// Track direct calls through transparent function types and flag results
/// whose representation still needs adaptation.
fn callable_aliases(mapping: &DomModuleMapping) -> BTreeMap<&str, bool> {
    let mut callable = BTreeMap::new();
    let mut references = Vec::new();
    for module in &mapping.modules {
        let Some(target) = module.alias_target.as_deref() else {
            continue;
        };
        let name = module.module_path.as_str();
        match core_type_from_text(target) {
            Some(CoreType::Arrow { return_type, .. }) => {
                callable.insert(name, needs_return_adapter(&return_type));
            }
            Some(
                CoreType::Named(target)
                | CoreType::Apply {
                    constructor: target,
                    ..
                },
            ) => {
                references.push((name, target));
            }
            _ => {}
        }
    }
    loop {
        let previous = callable.len();
        for (name, target) in &references {
            if let Some(requires_adapter) = callable.get(target.as_str()).copied() {
                callable.insert(*name, requires_adapter);
            }
        }
        if callable.len() == previous {
            return callable;
        }
    }
}

fn needs_return_adapter(result: &CoreType) -> bool {
    match result {
        CoreType::Apply { constructor, .. } => matches!(
            constructor.as_str(),
            "Option" | "std.core.Option" | "std.core.Option.Option"
        ),
        CoreType::Union(arms) => arms.iter().any(needs_return_adapter),
        _ => false,
    }
}

/// Renders the skipped-declarations manifest.
pub(super) fn render_skipped_manifest(
    manifest: &TsInputManifest,
    manifest_path: &Path,
    mapping: &DomModuleMapping,
) -> Result<String, String> {
    let skipped = skipped_manifest_entries(&mapping.skipped);
    serde_json::to_string_pretty(&json!({
        "schema": "terlan.std.js.skipped-declarations.v1",
        "generator": manifest.generator.name,
        "generator_version": manifest.generator.version,
        "input_manifest": manifest_path.display().to_string(),
        "target_profile": manifest.target_profile,
        "skipped": skipped,
    }))
    .map(|json| format!("{json}\n"))
    .map_err(|err| format!("ts_bindgen.skipped_manifest_render_failed: {err}"))
}

/// Converts skipped declarations into JSON with unique source labels.
fn skipped_manifest_entries(skipped: &[DomSkippedDeclaration]) -> Vec<serde_json::Value> {
    let mut seen = BTreeMap::new();
    let mut used = skipped
        .iter()
        .map(|entry| entry.source.clone())
        .collect::<BTreeSet<_>>();
    skipped
        .iter()
        .map(|entry| {
            let source = unique_skipped_source(&entry.source, &mut seen, &mut used);
            skipped_manifest_entry(entry, source)
        })
        .collect()
}

/// Returns a deterministic unique skipped source label.
fn unique_skipped_source(
    source: &str,
    seen: &mut BTreeMap<String, usize>,
    used: &mut BTreeSet<String>,
) -> String {
    let count = seen.entry(source.to_string()).or_insert(0);
    *count += 1;
    if *count == 1 {
        return source.to_string();
    }
    loop {
        let candidate = format!("{source}#{}", *count);
        if used.insert(candidate.clone()) {
            return candidate;
        }
        *count += 1;
    }
}

/// Converts a skipped declaration into JSON.
fn skipped_manifest_entry(skipped: &DomSkippedDeclaration, source: String) -> serde_json::Value {
    json!({
        "source": source,
        "reason": skipped.reason,
        "detail": skipped.detail,
    })
}

#[cfg(test)]
#[path = "ts_dom_manifest_test.rs"]
mod tests;
