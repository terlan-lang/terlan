use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

use super::inventory::{render_package, RustApiInventory};
use super::resolution::ResolvedRustCrate;
use super::RustBindingRequest;

#[test]
fn crate_request_accepts_arbitrary_names_and_exact_versions() {
    assert_eq!(
        RustBindingRequest::parse("tokenizers@0.23.2"),
        Ok(RustBindingRequest {
            crate_name: "tokenizers".into(),
            version_requirement: "0.23.2".into(),
        })
    );
    assert_eq!(
        RustBindingRequest::parse("custom-native"),
        Ok(RustBindingRequest {
            crate_name: "custom-native".into(),
            version_requirement: "*".into(),
        })
    );
    assert!(RustBindingRequest::parse("bad crate").is_err());
    assert!(RustBindingRequest::parse("tokenizers@;echo").is_err());
}

#[test]
fn rustdoc_inventory_generates_types_functions_methods_and_rejections() {
    let resolved = fixture_crate();
    let inventory = RustApiInventory::from_rustdoc(&resolved).expect("project rustdoc fixture");
    assert!(inventory.types.contains("Demo"));
    assert_eq!(inventory.bindings.len(), 2);
    assert_eq!(inventory.unsupported.len(), 2);
    assert!(inventory
        .unsupported
        .iter()
        .any(|item| format!("{item:?}").contains("rust_generic_callable")));

    let out = temporary_path("generic-rust-bindings");
    render_package(&resolved, &inventory, &out).expect("render generic package");
    let source = fs::read_to_string(out.join("src/native/demo_crate/Bindings.terl"))
        .expect("read generated source");
    assert!(source.contains("pub opaque type Demo."));
    assert!(source.contains("pub add(left: Int, right: Int): Int."));
    assert!(source.contains("pub (receiver: Demo) value(): Int."));
    crate::terlan_syntax::parse_module_as_syntax_output(&source)
        .expect("generated Rust binding source must parse as Terlan");
    let manifest =
        fs::read_to_string(out.join("bindings/rust-api.json")).expect("read generated inventory");
    assert!(manifest.contains("terlan.rust-bindings.v1"));
    assert!(manifest.contains("native_bindgen.rust_generic_callable"));
    let package = fs::read_to_string(out.join("terlan.toml")).expect("read package manifest");
    assert!(package.contains("helper_env = \"TERLAN_DEMO_CRATE_NATIVE_BOUNDARY_HELPER_PATH\""));
    let refusal = render_package(&resolved, &inventory, &out)
        .expect_err("generator must not overwrite an existing package");
    assert!(refusal.contains("refusing to generate into non-empty output directory"));
    fs::remove_dir_all(out).expect("remove generated package");
}

fn fixture_crate() -> ResolvedRustCrate {
    let function = |inputs, output, params| {
        json!({
            "function": {
                "sig": {"inputs": inputs, "output": output, "is_c_variadic": false},
                "generics": {"params": params, "where_predicates": []},
                "header": {"is_const": false, "is_unsafe": false, "is_async": false, "abi": "Rust"},
                "has_body": true
            }
        })
    };
    ResolvedRustCrate {
        name: "demo-crate".into(),
        version: "1.2.3".into(),
        rustdoc: json!({
            "index": {
                "1": {"id": 1, "crate_id": 0, "name": "Demo", "visibility": "public", "inner": {"struct": {"kind": {"unit": true}, "generics": {"params": [], "where_predicates": []}, "impls": [3]}}},
                "2": {"id": 2, "crate_id": 0, "name": "add", "visibility": "public", "inner": function(json!([["left", {"primitive": "i64"}], ["right", {"primitive": "i64"}]]), json!({"primitive": "i64"}), json!([]))},
                "3": {"id": 3, "crate_id": 0, "name": null, "visibility": "public", "inner": {"impl": {"trait": null, "items": [4, 5]}}},
                "4": {"id": 4, "crate_id": 0, "name": "value", "visibility": "public", "inner": function(json!([["self", {"borrowed_ref": {"lifetime": null, "is_mutable": false, "type": {"generic": "Self"}}}]]), json!({"primitive": "i32"}), json!([]))},
                "5": {"id": 5, "crate_id": 0, "name": "convert", "visibility": "public", "inner": function(json!([["value", {"generic": "T"}]]), json!({"generic": "T"}), json!([{"name": "T", "kind": {"type": {"bounds": [], "default": null, "is_synthetic": false}}}]))}
                ,"6": {"id": 6, "crate_id": 0, "name": "Service", "visibility": "public", "inner": {"trait": {"items": [7]}}}
                ,"7": {"id": 7, "crate_id": 0, "name": "call", "visibility": "public", "inner": function(json!([["self", {"borrowed_ref": {"lifetime": null, "is_mutable": false, "type": {"generic": "Self"}}}]]), json!({"primitive": "bool"}), json!([]))}
            },
            "paths": {
                "1": {"crate_id": 0, "path": ["demo_crate", "Demo"], "kind": "struct"},
                "2": {"crate_id": 0, "path": ["demo_crate", "add"], "kind": "function"},
                "6": {"crate_id": 0, "path": ["demo_crate", "Service"], "kind": "trait"}
            }
        }),
    }
}

fn temporary_path(label: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!("terlan-{label}-{}-{stamp}", std::process::id()))
}
