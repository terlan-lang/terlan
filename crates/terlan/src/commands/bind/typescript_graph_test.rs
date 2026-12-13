use super::*;
use serde_json::Value;

fn fixture(sources: &[(&str, &str)]) -> (tempfile::TempDir, Options, Value) {
    let root = tempfile::tempdir().unwrap();
    for (name, text) in sources {
        let path = root.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let options = Options {
        input: "Root.d.ts".into(),
        namespace: Some("fixture.sdk".into()),
        output: root.path().join("generated"),
    };
    generate(root.path(), &options).unwrap();
    let bindings = serde_json::from_str(
        &std::fs::read_to_string(options.output.join("std/js/manifests/std_js_bindings.json"))
            .unwrap(),
    )
    .unwrap();
    (root, options, bindings)
}

fn generated_interface(source: &str) -> crate::terlan_hir::ModuleInterface {
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source)
        .expect("generated source must parse");
    crate::terlan_hir::syntax_module_output_to_interface(&syntax)
}

fn generated_function(source: &str, name: &str) -> crate::terlan_hir::FunctionSignature {
    generated_interface(source)
        .functions
        .into_values()
        .find(|function| function.name == name)
        .unwrap_or_else(|| panic!("missing generated declaration {name}"))
}

fn assert_generated_bounds(source: &str, name: &str, expected: &[&str]) {
    let function = generated_function(source, name);
    let bounds = function
        .generic_bounds
        .iter()
        .map(|bound| crate::terlan_hir::public_type_text(bound))
        .collect::<Vec<_>>();
    let actual =
        crate::terlan_typeck::core_generic_bounds_from_texts(&bounds, &function.generic_params)
            .expect("generated constraints must lower to Core types");
    let expected = expected
        .iter()
        .map(|bound| {
            crate::terlan_typeck::core_type_from_text(bound).expect("expected trait application")
        })
        .collect::<Vec<_>>();
    assert_eq!(actual.len(), expected.len(), "{name}: {actual:?}");
    for bound in expected {
        assert!(
            actual.contains(&bound),
            "{name}: missing {bound:?} in {actual:?}"
        );
    }
}

fn module<'a>(bindings: &'a Value, name: &str) -> &'a Value {
    bindings["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["module"] == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

fn member<'a>(module: &'a Value, name: &str) -> &'a Value {
    module["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("missing {name}: {module}"))
}

#[path = "typescript_graph_test/part_1_test.rs"]
mod part_1;
#[path = "typescript_graph_test/part_2_test.rs"]
mod part_2;
#[path = "typescript_graph_test/part_3_test.rs"]
mod part_3;
#[path = "typescript_graph_test/part_4_test.rs"]
mod part_4;
#[path = "typescript_graph_test/part_5_test.rs"]
mod part_5;
