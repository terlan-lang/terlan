//! Finite ABI specializations for generic Rust callables.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::inventory::RustAdapterType;

/// Selects generic parameters with one representation-safe boundary value.
pub(super) fn generic_specializations(
    function: &Value,
    index: &serde_json::Map<String, Value>,
) -> Result<BTreeMap<String, RustAdapterType>, &'static str> {
    let mut specializations = BTreeMap::new();
    let parameters = function["generics"]["params"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for parameter in parameters {
        if parameter["kind"]["lifetime"].is_object() {
            continue;
        }
        let Some(name) = parameter["name"].as_str() else {
            return Err("native_bindgen.rust_generic_callable");
        };
        let mut bounds = parameter["kind"]["type"]["bounds"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for predicate in function["generics"]["where_predicates"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            if predicate["bound_predicate"]["type"]["generic"].as_str() == Some(name) {
                bounds.extend(
                    predicate["bound_predicate"]["bounds"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default(),
                );
            }
        }
        let Some(specialization) = bounds
            .iter()
            .find_map(|bound| specialize_generic_bound(bound, index))
        else {
            return Err("native_bindgen.rust_generic_callable");
        };
        specializations.insert(name.to_string(), specialization);
    }
    Ok(specializations)
}

fn specialize_generic_bound(
    bound: &Value,
    index: &serde_json::Map<String, Value>,
) -> Option<RustAdapterType> {
    let trait_path = &bound["trait_bound"]["trait"];
    let trait_name = trait_path["path"].as_str()?;
    let argument = type_arguments(&trait_path["args"]).into_iter().next()?;
    match trait_name {
        "AsRef" if type_path_name(&argument) == Some("Path") => Some(RustAdapterType::String),
        "AsRef" if argument["primitive"].as_str() == Some("str") => Some(RustAdapterType::String),
        "Into"
            if string_converts_to(
                &id_text(&argument["resolved_path"]["id"]),
                index,
                &mut BTreeSet::new(),
            ) =>
        {
            Some(RustAdapterType::String)
        }
        _ => None,
    }
}

fn string_converts_to(
    target_id: &str,
    index: &serde_json::Map<String, Value>,
    visited: &mut BTreeSet<String>,
) -> bool {
    if target_id.is_empty() || !visited.insert(target_id.to_string()) {
        return false;
    }
    let Some(target) = index.get(target_id) else {
        return false;
    };
    item_impls(target).is_some_and(|implementations| {
        implementations.iter().any(|implementation_id| {
            let Some(implementation) = index.get(&id_text(implementation_id)) else {
                return false;
            };
            let body = &implementation["inner"]["impl"];
            if body["trait"]["path"].as_str() != Some("From") || !body["blanket_impl"].is_null() {
                return false;
            }
            let Some(source) = type_arguments(&body["trait"]["args"]).into_iter().next() else {
                return false;
            };
            if type_path_name(&source) == Some("String") {
                return true;
            }
            if source["resolved_path"].is_object() {
                return string_converts_to(
                    &id_text(&source["resolved_path"]["id"]),
                    index,
                    visited,
                );
            }
            source["generic"].as_str().is_some_and(|generic| {
                generic_into_targets(body, generic)
                    .into_iter()
                    .any(|id| string_converts_to(&id, index, visited))
            })
        })
    })
}

fn generic_into_targets(implementation: &Value, generic: &str) -> Vec<String> {
    let mut bounds = implementation["generics"]["params"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|parameter| parameter["name"].as_str() == Some(generic))
        .flat_map(|parameter| {
            parameter["kind"]["type"]["bounds"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .collect::<Vec<_>>();
    bounds.extend(
        implementation["generics"]["where_predicates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|predicate| {
                predicate["bound_predicate"]["type"]["generic"].as_str() == Some(generic)
            })
            .flat_map(|predicate| {
                predicate["bound_predicate"]["bounds"]
                    .as_array()
                    .into_iter()
                    .flatten()
            }),
    );
    bounds
        .into_iter()
        .filter(|bound| bound["trait_bound"]["trait"]["path"].as_str() == Some("Into"))
        .filter_map(|bound| {
            type_arguments(&bound["trait_bound"]["trait"]["args"])
                .into_iter()
                .next()
        })
        .map(|target| id_text(&target["resolved_path"]["id"]))
        .filter(|id| !id.is_empty())
        .collect()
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

fn type_path_name(value: &Value) -> Option<&str> {
    value["resolved_path"]["path"].as_str()
}

fn item_impls(item: &Value) -> Option<&Vec<Value>> {
    ["struct", "enum", "union"]
        .iter()
        .find_map(|kind| item["inner"][kind]["impls"].as_array())
}

fn id_text(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_string)
        .or_else(|| value.as_u64().map(|id| id.to_string()))
        .unwrap_or_default()
}
