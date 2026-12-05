//! Public rustdoc inventory projection into a deterministic Terlan package.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use super::resolution::ResolvedRustCrate;

#[derive(Debug, Clone, Serialize)]
pub(super) struct RustBinding {
    rust_path: String,
    terlan_name: String,
    kind: String,
    receiver: Option<String>,
    parameters: Vec<RustParameter>,
    result: String,
}

#[derive(Debug, Clone, Serialize)]
struct RustParameter {
    name: String,
    r#type: String,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct UnsupportedRustItem {
    rust_path: String,
    reason: String,
}

#[derive(Debug)]
pub(super) struct RustApiInventory {
    pub(super) types: BTreeSet<String>,
    pub(super) bindings: Vec<RustBinding>,
    pub(super) unsupported: Vec<UnsupportedRustItem>,
}

#[derive(Serialize)]
struct RustApiManifest<'a> {
    schema: &'static str,
    crate_name: &'a str,
    crate_version: &'a str,
    bindings: &'a [RustBinding],
    unsupported: &'a [UnsupportedRustItem],
}

impl RustApiInventory {
    pub(super) fn from_rustdoc(resolved: &ResolvedRustCrate) -> Result<Self, String> {
        let index = object(&resolved.rustdoc, "index")?;
        let paths = object(&resolved.rustdoc, "paths")?;
        let mut type_names = BTreeMap::new();
        let mut types = BTreeSet::from(["NativeError".to_string()]);
        for (id, path) in paths {
            if path["crate_id"].as_u64() != Some(0) || !type_kind(&path["kind"]) {
                continue;
            }
            let Some(segments) = path["path"].as_array() else {
                continue;
            };
            let Some(name) = segments.last().and_then(Value::as_str) else {
                continue;
            };
            let terlan = unique_type_name(name, &types);
            types.insert(terlan.clone());
            type_names.insert(id.clone(), terlan);
        }

        let mut bindings = Vec::new();
        let mut unsupported = Vec::new();
        let mut callable_keys = BTreeSet::new();
        for (id, path) in paths {
            if path["crate_id"].as_u64() != Some(0) || path["kind"].as_str() != Some("function") {
                continue;
            }
            let Some(item) = index.get(id) else { continue };
            let rust_path = path_text(path).unwrap_or_else(|| id.clone());
            project_function(
                item,
                rust_path,
                None,
                &type_names,
                &mut callable_keys,
                &mut bindings,
                &mut unsupported,
            );
        }
        for (type_id, owner_name) in &type_names {
            let Some(item) = index.get(type_id) else {
                continue;
            };
            let Some(impl_ids) = item_impls(item) else {
                continue;
            };
            let owner_path = paths
                .get(type_id)
                .and_then(path_text)
                .unwrap_or_else(|| owner_name.clone());
            for impl_id in impl_ids {
                let Some(implementation) = index.get(&id_text(impl_id)) else {
                    continue;
                };
                let Some(implementation_body) = implementation["inner"]["impl"].as_object() else {
                    continue;
                };
                if !implementation_body["trait"].is_null() {
                    continue;
                }
                let Some(items) = implementation_body["items"].as_array() else {
                    continue;
                };
                for function_id in items {
                    let Some(function) = index.get(&id_text(function_id)) else {
                        continue;
                    };
                    if function["visibility"].as_str() != Some("public")
                        || function["inner"]["function"].is_null()
                    {
                        continue;
                    }
                    let name = function["name"].as_str().unwrap_or("unnamed");
                    project_function(
                        function,
                        format!("{owner_path}::{name}"),
                        Some(owner_name),
                        &type_names,
                        &mut callable_keys,
                        &mut bindings,
                        &mut unsupported,
                    );
                }
            }
        }
        for (trait_id, path) in paths {
            if path["crate_id"].as_u64() != Some(0) || path["kind"].as_str() != Some("trait") {
                continue;
            }
            let Some(trait_item) = index.get(trait_id) else {
                continue;
            };
            let trait_path = path_text(path).unwrap_or_else(|| trait_id.clone());
            let Some(items) = trait_item["inner"]["trait"]["items"].as_array() else {
                continue;
            };
            for item_id in items {
                let Some(item) = index.get(&id_text(item_id)) else {
                    continue;
                };
                if !item["inner"]["function"].is_null() {
                    unsupported.push(unsupported_item(
                        format!(
                            "{trait_path}::{}",
                            item["name"].as_str().unwrap_or("unnamed")
                        ),
                        "native_bindgen.rust_trait_callable_requires_adapter",
                    ));
                }
            }
        }
        bindings.sort_by(|left, right| left.rust_path.cmp(&right.rust_path));
        unsupported.sort_by(|left, right| left.rust_path.cmp(&right.rust_path));
        types.remove("NativeError");
        Ok(Self {
            types,
            bindings,
            unsupported,
        })
    }
}

fn project_function(
    item: &Value,
    rust_path: String,
    owner: Option<&String>,
    type_names: &BTreeMap<String, String>,
    callable_keys: &mut BTreeSet<String>,
    bindings: &mut Vec<RustBinding>,
    unsupported: &mut Vec<UnsupportedRustItem>,
) {
    let function = &item["inner"]["function"];
    if function["header"]["is_unsafe"].as_bool() == Some(true) {
        unsupported.push(unsupported_item(
            rust_path,
            "native_bindgen.rust_unsafe_callable",
        ));
        return;
    }
    if function["header"]["is_async"].as_bool() == Some(true) {
        unsupported.push(unsupported_item(
            rust_path,
            "native_bindgen.rust_async_callable",
        ));
        return;
    }
    let generics = &function["generics"]["params"];
    if generics.as_array().is_some_and(|params| {
        params
            .iter()
            .any(|parameter| !parameter["kind"]["lifetime"].is_object())
    }) {
        unsupported.push(unsupported_item(
            rust_path,
            "native_bindgen.rust_generic_callable",
        ));
        return;
    }
    let name = item["name"].as_str().unwrap_or("unnamed");
    let Some(inputs) = function["sig"]["inputs"].as_array() else {
        unsupported.push(unsupported_item(
            rust_path,
            "native_bindgen.rust_signature_missing",
        ));
        return;
    };
    let mut receiver = None;
    let mut parameters = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let Some(pair) = input.as_array() else { return };
        let input_name = pair.first().and_then(Value::as_str).unwrap_or("argument");
        let Some(input_type) = pair.get(1) else {
            return;
        };
        if index == 0 && input_name == "self" {
            if input_type["borrowed_ref"].is_null() {
                unsupported.push(unsupported_item(
                    rust_path,
                    "native_bindgen.rust_owned_receiver",
                ));
                return;
            }
            receiver = owner.cloned();
            continue;
        }
        let projected = match project_type(input_type, owner, type_names) {
            Ok(projected) => projected,
            Err(reason) => {
                unsupported.push(unsupported_item(rust_path, reason));
                return;
            }
        };
        parameters.push(RustParameter {
            name: safe_lower_identifier(input_name, index),
            r#type: projected,
        });
    }
    let result = match project_output(&function["sig"]["output"], owner, type_names) {
        Ok(result) => result,
        Err(reason) => {
            unsupported.push(unsupported_item(rust_path, reason));
            return;
        }
    };
    let terlan_name = if receiver.is_some() {
        safe_lower_identifier(name, 0)
    } else if let Some(owner_name) = owner {
        format!(
            "{}_{}",
            snake_case(owner_name),
            safe_lower_identifier(name, 0)
        )
    } else {
        safe_lower_identifier(name, 0)
    };
    let key = format!("{}::{terlan_name}", receiver.as_deref().unwrap_or("module"));
    if !callable_keys.insert(key) {
        unsupported.push(unsupported_item(
            rust_path,
            "native_bindgen.rust_overload_ambiguous",
        ));
        return;
    }
    bindings.push(RustBinding {
        rust_path,
        terlan_name,
        kind: if receiver.is_some() {
            "method"
        } else {
            "function"
        }
        .into(),
        receiver,
        parameters,
        result,
    });
}

fn project_output(
    value: &Value,
    owner: Option<&String>,
    type_names: &BTreeMap<String, String>,
) -> Result<String, &'static str> {
    if value.is_null() {
        Ok("Unit".into())
    } else if let Some(reference) = value["borrowed_ref"].as_object() {
        let inner = &reference["type"];
        if inner["primitive"].is_null() && inner["slice"].is_null() {
            return Err("native_bindgen.rust_borrowed_return");
        }
        project_type(inner, owner, type_names)
    } else {
        project_type(value, owner, type_names)
    }
}

fn project_type(
    value: &Value,
    owner: Option<&String>,
    type_names: &BTreeMap<String, String>,
) -> Result<String, &'static str> {
    if let Some(primitive) = value["primitive"].as_str() {
        return match primitive {
            "bool" => Ok("Bool".into()),
            "f32" | "f64" => Ok("Float".into()),
            "char" | "str" => Ok("String".into()),
            "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64"
            | "u128" | "usize" => Ok("Int".into()),
            _ => Err("native_bindgen.rust_primitive_unsupported"),
        };
    }
    if let Some(generic) = value["generic"].as_str() {
        return if generic == "Self" {
            owner.cloned().ok_or("native_bindgen.rust_unbound_self")
        } else {
            Err("native_bindgen.rust_generic_type")
        };
    }
    if let Some(reference) = value["borrowed_ref"].as_object() {
        return project_type(&reference["type"], owner, type_names);
    }
    if let Some(slice) = value["slice"].as_object() {
        return Ok(format!(
            "List[{}]",
            project_type(&Value::Object(slice.clone()), owner, type_names)?
        ));
    }
    if let Some(tuple) = value["tuple"].as_array() {
        if tuple.is_empty() {
            return Ok("Unit".into());
        }
        let fields = tuple
            .iter()
            .map(|field| project_type(field, owner, type_names))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(format!("{{{}}}", fields.join(", ")));
    }
    let Some(path) = value["resolved_path"].as_object() else {
        return Err("native_bindgen.rust_type_unsupported");
    };
    let name = path["path"].as_str().unwrap_or_default();
    let arguments = type_arguments(&path["args"]);
    match name {
        "String" | "PathBuf" | "OsString" => Ok("String".into()),
        "Vec" => unary_type("List", &arguments, owner, type_names),
        "Option" => unary_type("Option", &arguments, owner, type_names),
        "Result" => {
            let ok = arguments
                .first()
                .ok_or("native_bindgen.rust_result_shape")
                .and_then(|argument| project_type(argument, owner, type_names))?;
            Ok(format!("Result[{ok}, NativeError]"))
        }
        _ => {
            let id = id_text(&path["id"]);
            type_names
                .get(&id)
                .cloned()
                .ok_or("native_bindgen.rust_external_type")
        }
    }
}

fn unary_type(
    constructor: &str,
    arguments: &[Value],
    owner: Option<&String>,
    type_names: &BTreeMap<String, String>,
) -> Result<String, &'static str> {
    let value = arguments
        .first()
        .ok_or("native_bindgen.rust_generic_arity")?;
    Ok(format!(
        "{constructor}[{}]",
        project_type(value, owner, type_names)?
    ))
}

fn type_arguments(value: &Value) -> Vec<Value> {
    value["angle_bracketed"]["args"]
        .as_array()
        .map(|arguments| {
            arguments
                .iter()
                .filter_map(|argument| argument.get("type").cloned())
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn render_package(
    resolved: &ResolvedRustCrate,
    inventory: &RustApiInventory,
    out_dir: &Path,
) -> Result<(), String> {
    require_empty_destination(out_dir)?;
    let module_segment = snake_case(&resolved.name);
    let module_name = format!("native.{module_segment}.Bindings");
    let source_path = out_dir.join(format!("src/native/{module_segment}/Bindings.terl"));
    write_file(&source_path, &render_terlan_source(&module_name, inventory))?;
    let manifest = RustApiManifest {
        schema: "terlan.rust-bindings.v1",
        crate_name: &resolved.name,
        crate_version: &resolved.version,
        bindings: &inventory.bindings,
        unsupported: &inventory.unsupported,
    };
    write_file(
        &out_dir.join("bindings/rust-api.json"),
        &format!(
            "{}\n",
            serde_json::to_string_pretty(&manifest).map_err(|error| error.to_string())?
        ),
    )?;
    write_file(
        &out_dir.join("bindings/skipped-symbols.json"),
        &format!(
            "{}\n",
            serde_json::to_string_pretty(&inventory.unsupported)
                .map_err(|error| error.to_string())?
        ),
    )?;
    write_file(
        &out_dir.join("terlan.toml"),
        &format!(
            "[package]\nname = \"terlan-{}\"\nversion = {:?}\nnamespace = \"native.{}\"\n\n[build]\nsource_roots = [\"src\"]\nartifact = \"library\"\n\n[native.rust]\ncrate = \"terlan_{}_native\"\npath = \"native/rust\"\nhelper = \"terlan-{}-native-boundary\"\nhelper_env = {:?}\n",
            resolved.name,
            resolved.version,
            module_segment,
            module_segment,
            resolved.name,
            helper_environment_name(&resolved.name)
        ),
    )?;
    write_file(
        &out_dir.join("native/rust/Cargo.toml"),
        &format!(
            "[package]\nname = \"terlan-{}-native\"\nversion = {:?}\nedition = \"2024\"\n\n[dependencies]\n{} = {{ version = \"={}\" }}\n",
            resolved.name, resolved.version, resolved.name, resolved.version
        ),
    )?;
    write_file(
        &out_dir.join("native/rust/src/lib.rs"),
        &format!(
            "#![forbid(unsafe_code)]\n\n/// Exact upstream crate selected by the generated binding inventory.\npub const UPSTREAM_CRATE: &str = {:?};\n/// Exact upstream version selected by Cargo.\npub const UPSTREAM_VERSION: &str = {:?};\n",
            resolved.name, resolved.version
        ),
    )?;
    write_file(
        &out_dir.join("native/terlan-native.toml"),
        &render_native_manifest(resolved, inventory, &module_name),
    )?;
    write_file(
        &out_dir.join(format!("docs/native.{module_segment}.md")),
        &format!(
            "# native.{module_segment}\n\nGenerated from `{}` version `{}`. The checked `rust-api.json` inventory records every projected callable and every public callable rejected by the safe boundary projection.\n",
            resolved.name, resolved.version
        ),
    )
}

fn render_native_manifest(
    resolved: &ResolvedRustCrate,
    inventory: &RustApiInventory,
    module_name: &str,
) -> String {
    let mut output = format!(
        "[package]\nnamespace = {:?}\nadapter = \"rust\"\ncrate = {:?}\nstatus = \"generated\"\n\n[runtime]\nbridge = \"supervised_actor\"\nownership = \"opaque_handles\"\nhandle_generation_tokens = true\nexplicit_disposal = true\n",
        module_name.trim_end_matches(".Bindings"),
        format!("terlan-{}-native", resolved.name)
    );
    for binding in &inventory.bindings {
        let qualified = format!("{module_name}.{}", binding.terlan_name);
        let section = if binding.receiver.is_some() {
            "methods"
        } else {
            "functions"
        };
        output.push_str(&format!(
            "\n[{section}.{:?}]\nrust = {:?}\ninputs = [{}]\noutput = {:?}\n",
            qualified,
            binding.rust_path,
            binding
                .parameters
                .iter()
                .map(|parameter| format!("{:?}", parameter.r#type))
                .collect::<Vec<_>>()
                .join(", "),
            binding.result
        ));
        if let Some(receiver) = &binding.receiver {
            output.push_str(&format!("receiver = {receiver:?}\n"));
        }
    }
    output
}

fn render_terlan_source(module_name: &str, inventory: &RustApiInventory) -> String {
    let mut source = format!(
        "module {module_name}.\n\nimport std.core.List.\nimport std.core.Option.\nimport std.core.Result.\n\n/** Native failure reported by the generated Rust adapter. */\npub opaque type NativeError.\n"
    );
    for type_name in &inventory.types {
        source.push_str(&format!(
            "/** Opaque value owned by the upstream Rust crate. */\npub opaque type {type_name}.\n"
        ));
    }
    for binding in &inventory.bindings {
        source.push_str("\n/** Generated representation-safe Rust binding. */\n@compiler.native {");
        source.push_str(&format!("rust.{}", binding.rust_path.replace("::", ".")));
        source.push_str("}\n");
        source.push_str("pub ");
        if let Some(receiver) = &binding.receiver {
            source.push_str(&format!("(receiver: {receiver}) "));
        }
        source.push_str(&binding.terlan_name);
        source.push('(');
        source.push_str(
            &binding
                .parameters
                .iter()
                .map(|parameter| format!("{}: {}", parameter.name, parameter.r#type))
                .collect::<Vec<_>>()
                .join(", "),
        );
        source.push_str(&format!("): {}.\n", binding.result));
    }
    source
}

fn item_impls(item: &Value) -> Option<&Vec<Value>> {
    ["struct", "enum", "union"]
        .iter()
        .find_map(|kind| item["inner"][kind]["impls"].as_array())
}

fn type_kind(value: &Value) -> bool {
    matches!(value.as_str(), Some("struct" | "enum" | "union"))
}

fn path_text(path: &Value) -> Option<String> {
    Some(
        path["path"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("::"),
    )
}

fn object<'a>(value: &'a Value, field: &str) -> Result<&'a serde_json::Map<String, Value>, String> {
    value[field]
        .as_object()
        .ok_or_else(|| format!("error[native_bindgen.rustdoc]: `{field}` is absent"))
}

fn id_text(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_string)
        .or_else(|| value.as_u64().map(|id| id.to_string()))
        .unwrap_or_default()
}

fn unsupported_item(rust_path: String, reason: &str) -> UnsupportedRustItem {
    UnsupportedRustItem {
        rust_path,
        reason: reason.into(),
    }
}

fn unique_type_name(name: &str, existing: &BTreeSet<String>) -> String {
    let base = safe_upper_identifier(name);
    if !existing.contains(&base) {
        return base;
    }
    (2..)
        .map(|suffix| format!("{base}{suffix}"))
        .find(|candidate| !existing.contains(candidate))
        .unwrap()
}

fn safe_upper_identifier(value: &str) -> String {
    let mut result = value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '_')
        .collect::<String>();
    if !result.starts_with(|character: char| character.is_ascii_uppercase()) {
        result.insert(0, 'T');
    }
    result
}

fn safe_lower_identifier(value: &str, index: usize) -> String {
    let result = snake_case(value);
    if result.is_empty() || !result.starts_with(|character: char| character.is_ascii_lowercase()) {
        format!("argument_{index}")
    } else {
        result
    }
}

fn snake_case(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn helper_environment_name(crate_name: &str) -> String {
    format!(
        "TERLAN_{}_NATIVE_BOUNDARY_HELPER_PATH",
        crate_name
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() {
                    character.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect::<String>()
    )
}

fn require_empty_destination(out_dir: &Path) -> Result<(), String> {
    if out_dir.exists()
        && fs::read_dir(out_dir)
            .map_err(|error| format!("failed to inspect `{}`: {error}", out_dir.display()))?
            .next()
            .transpose()
            .map_err(|error| error.to_string())?
            .is_some()
    {
        return Err(format!(
            "refusing to generate into non-empty output directory `{}`",
            out_dir.display()
        ));
    }
    fs::create_dir_all(out_dir)
        .map_err(|error| format!("failed to create `{}`: {error}", out_dir.display()))
}

fn write_file(path: &Path, contents: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create `{}`: {error}", parent.display()))?;
    }
    fs::write(path, contents)
        .map_err(|error| format!("failed to write `{}`: {error}", path.display()))
}
