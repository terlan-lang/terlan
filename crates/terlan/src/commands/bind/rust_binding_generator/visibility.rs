//! Public Rust path and deref-provider analysis.

use std::collections::BTreeMap;

use serde_json::Value;

pub(super) fn externally_visible_paths(
    rustdoc: &Value,
    index: &serde_json::Map<String, Value>,
    paths: &serde_json::Map<String, Value>,
) -> BTreeMap<String, String> {
    let root = id_text(&rustdoc["root"]);
    paths
        .iter()
        .filter_map(|(id, path)| {
            let segments = path["path"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>();
            let visible = externally_visible_path(&root, id, &segments, index)?;
            Some((id.clone(), visible.join("::")))
        })
        .collect()
}

fn externally_visible_path(
    root: &str,
    target_id: &str,
    canonical: &[String],
    index: &serde_json::Map<String, Value>,
) -> Option<Vec<String>> {
    if root.is_empty() || canonical.len() < 2 {
        return Some(canonical.to_vec());
    }
    let mut module_id = root.to_string();
    let mut visible = vec![canonical[0].clone()];
    for segment in &canonical[1..canonical.len() - 1] {
        let module = index.get(&module_id)?;
        let items = module["inner"]["module"]["items"].as_array()?;
        if publicly_reexports(items, target_id, index) {
            visible.push(canonical.last()?.clone());
            return Some(visible);
        }
        let (child_id, named_publicly) = child_module(items, segment, index)?;
        if named_publicly {
            visible.push(segment.clone());
        }
        module_id = child_id;
    }
    visible.push(canonical.last()?.clone());
    Some(visible)
}

fn publicly_reexports(
    items: &[Value],
    target_id: &str,
    index: &serde_json::Map<String, Value>,
) -> bool {
    items.iter().any(|candidate| {
        let Some(candidate) = index.get(&id_text(candidate)) else {
            return false;
        };
        candidate["visibility"].as_str() == Some("public")
            && id_text(&candidate["inner"]["use"]["id"]) == target_id
    })
}

fn child_module(
    items: &[Value],
    segment: &str,
    index: &serde_json::Map<String, Value>,
) -> Option<(String, bool)> {
    items.iter().find_map(|candidate| {
        let candidate_id = id_text(candidate);
        let candidate = index.get(&candidate_id)?;
        if candidate["name"].as_str() == Some(segment) && candidate["inner"]["module"].is_object() {
            return Some((
                candidate_id,
                candidate["visibility"].as_str() == Some("public"),
            ));
        }
        let imported = &candidate["inner"]["use"];
        let target_id = id_text(&imported["id"]);
        let target = index.get(&target_id)?;
        (candidate["visibility"].as_str() == Some("public")
            && imported["source"]
                .as_str()
                .is_some_and(|source| source.rsplit("::").next() == Some(segment))
            && target["inner"]["module"].is_object())
        .then_some((target_id, false))
    })
}

pub(super) fn deref_target(item: &Value, index: &serde_json::Map<String, Value>) -> Option<String> {
    for impl_id in item_impls(item)? {
        let implementation = &index.get(&id_text(impl_id))?["inner"]["impl"];
        if implementation["trait"]["path"].as_str() != Some("Deref") {
            continue;
        }
        for associated_id in implementation["items"].as_array()? {
            let associated = index.get(&id_text(associated_id))?;
            if associated["name"].as_str() == Some("Target") {
                return Some(id_text(
                    &associated["inner"]["assoc_type"]["type"]["resolved_path"]["id"],
                ));
            }
        }
    }
    None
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
