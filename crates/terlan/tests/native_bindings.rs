//! Validate adapter ownership contracts through the compiler's public CLI.
use std::{fs, path::Path, process::Command};

#[test]
fn release_policy_must_agree_with_worker_dispatch() {
    for (language, fixture) in [
        ("c", "c_abi_native_boundary"),
        ("cpp", "cpp_native_boundary"),
    ] {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(fixture);
        let dir = tempfile::tempdir().unwrap();
        for entry in fs::read_dir(&source).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                fs::copy(entry.path(), dir.path().join(entry.file_name())).unwrap();
            }
        }
        let manifest = dir.path().join("native-binding.json");
        let original: serde_json::Value =
            serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        for (role, key, value) in [
            ("dispose", "resource", "borrowed_handle"),
            ("constructor", "resource", "dispose_handle"),
            ("dispose", "returns", "Int"),
            ("dispose", "resource", "dispose_handle"),
        ] {
            let mut input = original.clone();
            let function = input["modules"][0]["functions"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|function| function["role"] == role)
                .unwrap();
            let operation = function["operation"].as_str().unwrap().to_string();
            let valid = function[key] == value;
            function[key] = value.into();
            fs::write(&manifest, serde_json::to_vec(&input).unwrap()).unwrap();
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(dir.path())
                .args([
                    "bind",
                    language,
                    "--manifest",
                    "native-binding.json",
                    "--out",
                    "generated",
                ])
                .output()
                .unwrap();
            let error = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                output.status.success(),
                valid,
                "{language} {operation}: {error}"
            );
            let metadata = dir.path().join("generated/native/terlan-native.toml");
            if valid {
                let parsed = fs::read_to_string(metadata)
                    .unwrap()
                    .parse::<toml::Table>()
                    .unwrap();
                assert!(parsed["functions"]
                    .as_table()
                    .unwrap()
                    .values()
                    .any(|entry| entry["operation"].as_str() == Some(&operation)
                        && entry["resource"].as_str() == Some("dispose_handle")));
            } else {
                assert!(
                    error.contains("native_bindgen.release_contract") && error.contains(&operation),
                    "{error}"
                );
                assert!(!metadata.exists());
            }
        }
    }
}
