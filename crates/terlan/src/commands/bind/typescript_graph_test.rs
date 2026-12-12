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
