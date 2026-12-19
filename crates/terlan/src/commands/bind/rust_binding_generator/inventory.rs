//! Public rustdoc inventory projection into a deterministic Terlan package.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use super::generics::generic_specializations;
use super::resolution::ResolvedRustCrate;
use super::visibility::{deref_target, externally_visible_paths};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RustAdapterType {
    Unit,
    Bool,
    Char,
    Int(String),
    IntList(String),
    OptionalInt(String),
    Float(String),
    String,
    Resource {
        rust_path: String,
        terlan_name: String,
    },
    Result(Box<RustAdapterType>),
}

impl RustAdapterType {
    fn terlan_type(&self) -> String {
        match self {
            Self::Unit => "Unit".into(),
            Self::Bool => "Bool".into(),
            Self::Char => "String".into(),
            Self::Int(_) => "Int".into(),
            Self::IntList(_) => "List[Int]".into(),
            Self::OptionalInt(_) => "Option[Int]".into(),
            Self::Float(_) => "Float".into(),
            Self::String => "String".into(),
            Self::Resource { terlan_name, .. } => terlan_name.clone(),
            Self::Result(value) => format!("Result[{}, NativeError]", value.terlan_type()),
        }
    }
}

#[derive(Debug, Clone)]
struct RustTypeInfo {
    rust_path: String,
    terlan_name: String,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct RustBinding {
    pub(super) rust_path: String,
    pub(super) terlan_name: String,
    pub(super) kind: String,
    pub(super) receiver: Option<String>,
    pub(super) parameters: Vec<RustParameter>,
    pub(super) result: String,
    #[serde(skip)]
    pub(super) receiver_rust_path: Option<String>,
    #[serde(skip)]
    pub(super) receiver_mutable: bool,
    #[serde(skip)]
    pub(super) result_adapter: RustAdapterType,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct RustParameter {
    pub(super) name: String,
    pub(super) r#type: String,
    #[serde(skip)]
    pub(super) adapter: RustAdapterType,
    #[serde(skip)]
    pub(super) pass: RustParameterPass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RustParameterPass {
    Copy,
    StringOwned,
    StringBorrowed,
    ResourceBorrowed,
    IntListBorrowed,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct UnsupportedRustItem {
    rust_path: String,
    reason: String,
}

struct RustProjection<'a> {
    callable_keys: &'a mut BTreeSet<String>,
    bindings: &'a mut Vec<RustBinding>,
    unsupported: &'a mut Vec<UnsupportedRustItem>,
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
        let external_paths = externally_visible_paths(&resolved.rustdoc, index, paths);
        let mut type_names = BTreeMap::new();
        let mut types = BTreeSet::from(["NativeError".to_string()]);
        for (id, path) in paths {
            if path["crate_id"].as_u64() != Some(0) || !type_kind(&path["kind"]) {
                continue;
            }
            let Some(item) = index.get(id) else { continue };
            if item_has_type_parameters(item) {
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
            type_names.insert(
                id.clone(),
                RustTypeInfo {
                    rust_path: external_paths
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| path_text(path).unwrap_or_else(|| name.to_string())),
                    terlan_name: terlan,
                },
            );
        }

        let mut bindings = Vec::new();
        let mut unsupported = Vec::new();
        let mut callable_keys = BTreeSet::new();
        for (id, path) in paths {
            if path["crate_id"].as_u64() != Some(0) || path["kind"].as_str() != Some("function") {
                continue;
            }
            let Some(item) = index.get(id) else { continue };
            let rust_path = external_paths
                .get(id)
                .cloned()
                .unwrap_or_else(|| path_text(path).unwrap_or_else(|| id.clone()));
            project_function(
                item,
                rust_path,
                None,
                index,
                &type_names,
                RustProjection {
                    callable_keys: &mut callable_keys,
                    bindings: &mut bindings,
                    unsupported: &mut unsupported,
                },
            );
        }
        for (type_id, owner) in &type_names {
            let Some(item) = index.get(type_id) else {
                continue;
            };
            let Some(impl_ids) = item_impls(item) else {
                continue;
            };
            let owner_path = owner.rust_path.clone();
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
                        Some(owner),
                        index,
                        &type_names,
                        RustProjection {
                            callable_keys: &mut callable_keys,
                            bindings: &mut bindings,
                            unsupported: &mut unsupported,
                        },
                    );
                }
            }
        }
        for (type_id, owner) in &type_names {
            let Some(item) = index.get(type_id) else {
                continue;
            };
            let Some(target_id) = deref_target(item, index) else {
                continue;
            };
            let Some(target) = index.get(&target_id) else {
                continue;
            };
            let Some(impl_ids) = item_impls(target) else {
                continue;
            };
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
                        format!("{}::{name}", owner.rust_path),
                        Some(owner),
                        index,
                        &type_names,
                        RustProjection {
                            callable_keys: &mut callable_keys,
                            bindings: &mut bindings,
                            unsupported: &mut unsupported,
                        },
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
    owner: Option<&RustTypeInfo>,
    index: &serde_json::Map<String, Value>,
    type_names: &BTreeMap<String, RustTypeInfo>,
    projection: RustProjection<'_>,
) {
    let RustProjection {
        callable_keys,
        bindings,
        unsupported,
    } = projection;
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
    let generic_types = match generic_specializations(function, index) {
        Ok(generic_types) => generic_types,
        Err(reason) => {
            unsupported.push(unsupported_item(rust_path, reason));
            return;
        }
    };
    let name = item["name"].as_str().unwrap_or("unnamed");
    let Some(inputs) = function["sig"]["inputs"].as_array() else {
        unsupported.push(unsupported_item(
            rust_path,
            "native_bindgen.rust_signature_missing",
        ));
        return;
    };
    let mut receiver = None;
    let mut receiver_mutable = false;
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
            receiver = owner.map(|owner| owner.terlan_name.clone());
            receiver_mutable = input_type["borrowed_ref"]["is_mutable"]
                .as_bool()
                .unwrap_or(false);
            continue;
        }
        let projected = match project_type(input_type, owner, type_names, &generic_types) {
            Ok(projected) => projected,
            Err(reason) => {
                unsupported.push(unsupported_item(rust_path, reason));
                return;
            }
        };
        parameters.push(RustParameter {
            name: safe_lower_identifier(input_name, index),
            r#type: projected.terlan_type(),
            pass: match parameter_pass(input_type, &projected) {
                Ok(pass) => pass,
                Err(reason) => {
                    unsupported.push(unsupported_item(rust_path, reason));
                    return;
                }
            },
            adapter: projected,
        });
    }
    let result_adapter = match project_output(
        &function["sig"]["output"],
        owner,
        type_names,
        &generic_types,
    ) {
        Ok(result) => result,
        Err(reason) => {
            unsupported.push(unsupported_item(rust_path, reason));
            return;
        }
    };
    let result = result_adapter.terlan_type();
    let terlan_name = if receiver.is_some() {
        safe_lower_identifier(name, 0)
    } else if let Some(owner) = owner {
        format!(
            "{}_{}",
            snake_case(&owner.terlan_name),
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
        receiver_rust_path: owner.map(|owner| owner.rust_path.clone()),
        receiver_mutable,
        result_adapter,
    });
}

fn parameter_pass(
    source: &Value,
    projected: &RustAdapterType,
) -> Result<RustParameterPass, &'static str> {
    if source["generic"].is_string() {
        return Ok(RustParameterPass::StringOwned);
    }
    if source["borrowed_ref"].is_object() {
        return match projected {
            RustAdapterType::String => Ok(RustParameterPass::StringBorrowed),
            RustAdapterType::IntList(_) => Ok(RustParameterPass::IntListBorrowed),
            RustAdapterType::Resource { .. }
                if source["borrowed_ref"]["is_mutable"].as_bool() == Some(true) =>
            {
                Err("native_bindgen.rust_mutable_resource_argument")
            }
            RustAdapterType::Resource { .. } => Ok(RustParameterPass::ResourceBorrowed),
            _ => Ok(RustParameterPass::Copy),
        };
    }
    match projected {
        RustAdapterType::String => Ok(RustParameterPass::StringOwned),
        RustAdapterType::Resource { .. } => Err("native_bindgen.rust_owned_resource_argument"),
        RustAdapterType::IntList(_)
        | RustAdapterType::OptionalInt(_)
        | RustAdapterType::Result(_)
        | RustAdapterType::Unit => Err("native_bindgen.rust_argument_shape"),
        _ => Ok(RustParameterPass::Copy),
    }
}

fn project_output(
    value: &Value,
    owner: Option<&RustTypeInfo>,
    type_names: &BTreeMap<String, RustTypeInfo>,
    generic_types: &BTreeMap<String, RustAdapterType>,
) -> Result<RustAdapterType, &'static str> {
    if value.is_null() {
        Ok(RustAdapterType::Unit)
    } else if let Some(reference) = value["borrowed_ref"].as_object() {
        let inner = &reference["type"];
        if inner["primitive"].is_null() && inner["slice"].is_null() {
            return Err("native_bindgen.rust_borrowed_return");
        }
        project_type(inner, owner, type_names, generic_types)
    } else {
        project_type(value, owner, type_names, generic_types)
    }
}

fn project_type(
    value: &Value,
    owner: Option<&RustTypeInfo>,
    type_names: &BTreeMap<String, RustTypeInfo>,
    generic_types: &BTreeMap<String, RustAdapterType>,
) -> Result<RustAdapterType, &'static str> {
    if let Some(primitive) = value["primitive"].as_str() {
        return match primitive {
            "bool" => Ok(RustAdapterType::Bool),
            "f32" | "f64" => Ok(RustAdapterType::Float(primitive.into())),
            "char" => Ok(RustAdapterType::Char),
            "str" => Ok(RustAdapterType::String),
            "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64"
            | "u128" | "usize" => Ok(RustAdapterType::Int(primitive.into())),
            _ => Err("native_bindgen.rust_primitive_unsupported"),
        };
    }
    if let Some(generic) = value["generic"].as_str() {
        return if generic == "Self" {
            owner
                .map(|owner| RustAdapterType::Resource {
                    rust_path: owner.rust_path.clone(),
                    terlan_name: owner.terlan_name.clone(),
                })
                .ok_or("native_bindgen.rust_unbound_self")
        } else {
            generic_types
                .get(generic)
                .cloned()
                .ok_or("native_bindgen.rust_generic_type")
        };
    }
    if let Some(reference) = value["borrowed_ref"].as_object() {
        return project_type(&reference["type"], owner, type_names, generic_types);
    }
    if let Some(element) = value["slice"].as_object() {
        return match project_type(
            &Value::Object(element.clone()),
            owner,
            type_names,
            generic_types,
        )? {
            RustAdapterType::Int(rust) => Ok(RustAdapterType::IntList(rust)),
            _ => Err("native_bindgen.rust_slice_element"),
        };
    }
    let Some(path) = value["resolved_path"].as_object() else {
        return Err("native_bindgen.rust_type_unsupported");
    };
    let name = path["path"].as_str().unwrap_or_default();
    let arguments = type_arguments(&path["args"]);
    match name {
        "String" | "PathBuf" | "OsString" => Ok(RustAdapterType::String),
        "Result" => {
            let ok = arguments
                .first()
                .ok_or("native_bindgen.rust_result_shape")
                .and_then(|argument| project_type(argument, owner, type_names, generic_types))?;
            Ok(RustAdapterType::Result(Box::new(ok)))
        }
        "Option" => {
            let value = arguments
                .first()
                .ok_or("native_bindgen.rust_option_shape")
                .and_then(|argument| project_type(argument, owner, type_names, generic_types))?;
            match value {
                RustAdapterType::Int(rust) => Ok(RustAdapterType::OptionalInt(rust)),
                _ => Err("native_bindgen.rust_option_value"),
            }
        }
        _ => {
            let id = id_text(&path["id"]);
            type_names
                .get(&id)
                .map(|ty| RustAdapterType::Resource {
                    rust_path: ty.rust_path.clone(),
                    terlan_name: ty.terlan_name.clone(),
                })
                .ok_or("native_bindgen.rust_external_type")
        }
    }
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
    write_file(
        &source_path,
        &render_terlan_source(&module_name, &module_segment, inventory),
    )?;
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
            "[package]\nname = \"terlan-{}-native\"\nversion = {:?}\nedition = \"2024\"\n\n[[bin]]\nname = \"terlan-{}-native-boundary\"\npath = \"src/main.rs\"\n\n[dependencies]\nbase64 = \"0.22\"\ngetrandom = \"0.3\"\n{} = {{ version = \"={}\" }}\n",
            resolved.name, resolved.version, resolved.name, resolved.name, resolved.version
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
        &out_dir.join("native/rust/src/main.rs"),
        &super::helper::render(&module_segment, inventory)?,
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

fn render_terlan_source(
    module_name: &str,
    operation_namespace: &str,
    inventory: &RustApiInventory,
) -> String {
    let mut source = format!(
        "module {module_name}.\n\nimport std.collections.List.\nimport std.core.Option.\nimport std.core.Result.\n\n/** Native failure reported by the generated Rust adapter. */\npub opaque type NativeError.\n"
    );
    for type_name in &inventory.types {
        source.push_str(&format!(
            "/** Opaque value owned by the upstream Rust crate. */\npub opaque type {type_name}.\n"
        ));
    }
    for binding in &inventory.bindings {
        source.push_str("\n/** Generated representation-safe Rust binding. */\n@compiler.native {");
        source.push_str(&format!(
            "{operation_namespace}.{}",
            binding.rust_path.replace("::", ".")
        ));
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

fn item_has_type_parameters(item: &Value) -> bool {
    ["struct", "enum", "union"].iter().any(|kind| {
        item["inner"][kind]["generics"]["params"]
            .as_array()
            .is_some_and(|parameters| !parameters.is_empty())
    })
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
