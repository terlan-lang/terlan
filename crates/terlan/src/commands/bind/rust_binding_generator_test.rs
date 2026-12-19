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
    assert!(inventory.types.contains("Tokenizer"));
    assert!(inventory.types.contains("Encoding"));
    assert_eq!(inventory.bindings.len(), 7);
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
    assert!(
        source.contains("pub tokenizer_from_file(file: String): Result[Tokenizer, NativeError].")
    );
    assert!(source.contains(
        "pub (receiver: Tokenizer) encode(input: String, add_special_tokens: Bool): Result[Encoding, NativeError]."
    ));
    assert!(source.contains(
        "pub (receiver: Tokenizer) decode(ids: List[Int], skip_special_tokens: Bool): Result[String, NativeError]."
    ));
    assert!(source.contains("pub (receiver: Tokenizer) token_to_id(token: String): Option[Int]."));
    assert!(source.contains("pub (receiver: Encoding) get_ids(): List[Int]."));
    assert!(source.contains("@compiler.native {demo_crate.demo_crate.Tokenizer.from_file}"));
    assert!(!source.contains("@compiler.native {rust."));
    let module = crate::terlan_syntax::parse_module_as_syntax_output(&source)
        .expect("generated Rust binding source must parse as Terlan");
    let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&module);
    let resolved_module =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&module, &interfaces)
            .module;
    let diagnostics =
        crate::terlan_typeck::type_check_syntax_module_output(&module, &resolved_module);
    assert!(
        diagnostics.is_empty(),
        "generated bindings: {diagnostics:?}"
    );
    let manifest =
        fs::read_to_string(out.join("bindings/rust-api.json")).expect("read generated inventory");
    assert!(manifest.contains("terlan.rust-bindings.v1"));
    assert!(manifest.contains("native_bindgen.rust_generic_callable"));
    let package = fs::read_to_string(out.join("terlan.toml")).expect("read package manifest");
    assert!(package.contains("helper_env = \"TERLAN_DEMO_CRATE_NATIVE_BOUNDARY_HELPER_PATH\""));
    let cargo = fs::read_to_string(out.join("native/rust/Cargo.toml"))
        .expect("read generated Cargo manifest");
    assert!(cargo.contains("[[bin]]"));
    assert!(cargo.contains("name = \"terlan-demo-crate-native-boundary\""));
    let helper =
        fs::read_to_string(out.join("native/rust/src/main.rs")).expect("read generated helper");
    assert!(helper.contains("demo_crate::Tokenizer::from_file(arg_0.clone())"));
    assert!(helper.contains("receiver_value.encode(arg_1.clone(), *arg_2)"));
    assert!(helper.contains("\"demo_crate.demo_crate.Tokenizer.decode\""));
    assert!(helper.contains("arg_1_converted.as_slice()"));
    assert!(helper.contains("receiver_value.token_to_id(arg_1.as_str())"));
    assert!(helper.contains("receiver_value.get_ids()"));
    assert!(helper.contains("ok_some_int"));
    assert!(helper.contains("ok_ints"));
    assert!(helper.contains("result_ok_handle"));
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
                ,"8": {"id": 8, "crate_id": 0, "name": "Tokenizer", "visibility": "public", "inner": {"struct": {"kind": {"unit": true}, "generics": {"params": [], "where_predicates": []}, "impls": [10]}}}
                ,"9": {"id": 9, "crate_id": 0, "name": "Encoding", "visibility": "public", "inner": {"struct": {"kind": {"unit": true}, "generics": {"params": [], "where_predicates": []}, "impls": [17]}}}
                ,"10": {"id": 10, "crate_id": 0, "name": null, "visibility": "public", "inner": {"impl": {"trait": null, "items": [11, 12, 14, 15]}}}
                ,"11": {"id": 11, "crate_id": 0, "name": "from_file", "visibility": "public", "inner": {"function": {"sig": {"inputs": [["file", {"generic": "P"}]], "output": {"resolved_path": {"path": "Result", "id": 79, "args": {"angle_bracketed": {"args": [{"type": {"generic": "Self"}}], "constraints": []}}}}, "is_c_variadic": false}, "generics": {"params": [{"name": "P", "kind": {"type": {"bounds": [{"trait_bound": {"trait": {"path": "AsRef", "id": 161, "args": {"angle_bracketed": {"args": [{"type": {"resolved_path": {"path": "Path", "id": 1090, "args": null}}}], "constraints": []}}}, "generic_params": [], "modifier": "none"}}], "default": null, "is_synthetic": false}}}], "where_predicates": []}, "header": {"is_const": false, "is_unsafe": false, "is_async": false, "abi": "Rust"}, "has_body": true}}}
                ,"12": {"id": 12, "crate_id": 0, "name": "encode", "visibility": "public", "inner": {"function": {"sig": {"inputs": [["self", {"borrowed_ref": {"lifetime": null, "is_mutable": false, "type": {"generic": "Self"}}}], ["input", {"generic": "E"}], ["add_special_tokens", {"primitive": "bool"}]], "output": {"resolved_path": {"path": "Result", "id": 79, "args": {"angle_bracketed": {"args": [{"type": {"resolved_path": {"path": "Encoding", "id": 9, "args": null}}}], "constraints": []}}}}, "is_c_variadic": false}, "generics": {"params": [{"name": "'s", "kind": {"lifetime": {"outlives": []}}}, {"name": "E", "kind": {"type": {"bounds": [], "default": null, "is_synthetic": false}}}], "where_predicates": [{"bound_predicate": {"type": {"generic": "E"}, "bounds": [{"trait_bound": {"trait": {"path": "Into", "id": 34, "args": {"angle_bracketed": {"args": [{"type": {"resolved_path": {"path": "EncodeInput", "id": 5001, "args": {"angle_bracketed": {"args": [{"lifetime": "'s"}], "constraints": []}}}}}], "constraints": []}}}, "generic_params": [], "modifier": "none"}}], "generic_params": []}}]}, "header": {"is_const": false, "is_unsafe": false, "is_async": false, "abi": "Rust"}, "has_body": true}}}
                ,"14": {"id": 14, "crate_id": 0, "name": "token_to_id", "visibility": "public", "inner": {"function": {"sig": {"inputs": [["self", {"borrowed_ref": {"lifetime": null, "is_mutable": false, "type": {"generic": "Self"}}}], ["token", {"borrowed_ref": {"lifetime": null, "is_mutable": false, "type": {"primitive": "str"}}}]], "output": {"resolved_path": {"path": "Option", "id": 80, "args": {"angle_bracketed": {"args": [{"type": {"primitive": "u32"}}], "constraints": []}}}}, "is_c_variadic": false}, "generics": {"params": [], "where_predicates": []}, "header": {"is_const": false, "is_unsafe": false, "is_async": false, "abi": "Rust"}, "has_body": true}}}
                ,"15": {"id": 15, "crate_id": 0, "name": "decode", "visibility": "public", "inner": {"function": {"sig": {"inputs": [["self", {"borrowed_ref": {"lifetime": null, "is_mutable": false, "type": {"generic": "Self"}}}], ["ids", {"borrowed_ref": {"lifetime": null, "is_mutable": false, "type": {"slice": {"primitive": "u32"}}}}], ["skip_special_tokens", {"primitive": "bool"}]], "output": {"resolved_path": {"path": "Result", "id": 79, "args": {"angle_bracketed": {"args": [{"type": {"resolved_path": {"path": "String", "id": 6000, "args": null}}}], "constraints": []}}}}, "is_c_variadic": false}, "generics": {"params": [], "where_predicates": []}, "header": {"is_const": false, "is_unsafe": false, "is_async": false, "abi": "Rust"}, "has_body": true}}}
                ,"16": {"id": 16, "crate_id": 0, "name": "get_ids", "visibility": "public", "inner": {"function": {"sig": {"inputs": [["self", {"borrowed_ref": {"lifetime": null, "is_mutable": false, "type": {"generic": "Self"}}}]], "output": {"borrowed_ref": {"lifetime": null, "is_mutable": false, "type": {"slice": {"primitive": "u32"}}}}, "is_c_variadic": false}, "generics": {"params": [], "where_predicates": []}, "header": {"is_const": false, "is_unsafe": false, "is_async": false, "abi": "Rust"}, "has_body": true}}}
                ,"17": {"id": 17, "crate_id": 0, "name": null, "visibility": "public", "inner": {"impl": {"trait": null, "items": [16]}}}
                ,"5001": {"id": 5001, "crate_id": 0, "name": "EncodeInput", "visibility": "public", "inner": {"enum": {"generics": {"params": [], "where_predicates": []}, "impls": [13]}}}
                ,"13": {"id": 13, "crate_id": 0, "name": null, "visibility": "default", "inner": {"impl": {"generics": {"params": [], "where_predicates": []}, "trait": {"path": "From", "id": 31, "args": {"angle_bracketed": {"args": [{"type": {"resolved_path": {"path": "String", "id": 6000, "args": null}}}], "constraints": []}}}, "for": {"resolved_path": {"path": "EncodeInput", "id": 5001, "args": null}}, "items": [], "blanket_impl": null}}}
            },
            "paths": {
                "1": {"crate_id": 0, "path": ["demo_crate", "Demo"], "kind": "struct"},
                "2": {"crate_id": 0, "path": ["demo_crate", "add"], "kind": "function"},
                "6": {"crate_id": 0, "path": ["demo_crate", "Service"], "kind": "trait"},
                "8": {"crate_id": 0, "path": ["demo_crate", "Tokenizer"], "kind": "struct"},
                "9": {"crate_id": 0, "path": ["demo_crate", "Encoding"], "kind": "struct"}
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
