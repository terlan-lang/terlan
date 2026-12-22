//! Validate adapter ownership contracts through the compiler's public CLI.
use std::{fs, path::Path, process::Command};

fn binding_fixture(fixture: &str) -> (tempfile::TempDir, serde_json::Value) {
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
    (dir, original)
}

fn generate_bindings(
    language: &str,
    dir: &tempfile::TempDir,
    input: &serde_json::Value,
) -> std::process::Output {
    let manifest = dir.path().join("native-binding.json");
    fs::write(&manifest, serde_json::to_vec(input).unwrap()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_terlc"))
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
        .unwrap()
}

#[test]
fn one_worker_routes_acquisitions_and_releases_to_the_same_helper() {
    for (language, fixture) in [
        ("c", "c_abi_native_boundary"),
        ("cpp", "cpp_native_boundary"),
    ] {
        let (dir, original) = binding_fixture(fixture);
        for (role, invalid) in [
            ("dispose", "foreign.handle.release"),
            ("constructor", "foreign.handle.new"),
            ("dispose", "release"),
            ("dispose", "Bad.handle.release"),
        ] {
            let mut input = original.clone();
            let operation = input["modules"][0]["functions"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|f| f["role"] == role)
                .unwrap();
            operation["operation"] = invalid.into();
            let output = generate_bindings(language, &dir, &input);
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{language} accepted {invalid}");
            assert!(
                error.contains("native_helper_namespace") && error.contains(invalid),
                "{language}: {error}"
            );
            assert!(!dir.path().join("generated").exists());
        }
        // A provider can publish a different source namespace, as libpq does.
        let mut input = original;
        for module in input["modules"].as_array_mut().unwrap() {
            for function in module["functions"].as_array_mut().unwrap() {
                let (_, path) = function["operation"]
                    .as_str()
                    .unwrap()
                    .split_once('.')
                    .unwrap();
                function["operation"] = format!("worker_2.{path}").into();
            }
        }
        let output = generate_bindings(language, &dir, &input);
        assert!(
            output.status.success(),
            "{language}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let manifest = fs::read_to_string(dir.path().join("generated/terlan.toml"))
            .unwrap()
            .parse::<toml::Table>()
            .unwrap();
        assert_eq!(
            manifest["package"]["namespace"].as_str(),
            input["package"]["namespace"].as_str()
        );
        assert_eq!(
            manifest["native"]["rust"]["helper_env"].as_str(),
            Some("TERLAN_WORKER_2_NATIVE_BOUNDARY_HELPER_PATH")
        );
    }
}

#[test]
fn release_policy_must_agree_with_worker_dispatch() {
    for (language, fixture) in [
        ("c", "c_abi_native_boundary"),
        ("cpp", "cpp_native_boundary"),
    ] {
        let (dir, original) = binding_fixture(fixture);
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
            if valid {
                function["visibility"] = "private".into();
            }
            let output = generate_bindings(language, &dir, &input);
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
                let owned_type = format!(
                    "{}.NativeBoundary",
                    original["modules"][0]["module"].as_str().unwrap()
                );
                let entry = parsed["functions"]
                    .as_table()
                    .unwrap()
                    .values()
                    .find(|entry| entry["operation"].as_str() == Some(&operation))
                    .unwrap();
                assert_eq!(entry["resource"].as_str(), Some("dispose_handle"));
                assert_eq!(entry["owned_input"].as_str(), Some(owned_type.as_str()));
                assert_eq!(entry["visibility"].as_str(), Some("private"));
                for other in parsed["functions"].as_table().unwrap().values() {
                    if other["resource"].as_str() != Some("dispose_handle") {
                        assert!(other.get("owned_input").is_none());
                    }
                }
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

#[test]
fn reserved_annotation_paths_cannot_silently_drop_contracts() {
    let dir = tempfile::tempdir().unwrap();
    let run = |source: &str, mode: &str| {
        fs::write(dir.path().join("Contract.terls"), source).unwrap();
        Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args([mode, "Contract.terls"])
            .output()
            .unwrap()
    };
    let source = "import std.core.Unit.\n@application.trace\nidentity(n: Int): Int -> n.\nassert(identity(2) == 2);\nUnit.\n";
    let ok = run(source, "run");
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    for path in ["compiler.intrinsc", "compiler.native.extra", "target.vmm"] {
        let invalid = source.replace("application.trace", path);
        for mode in ["check", "build"] {
            let output = run(&invalid, mode);
            let error = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(1), "{mode} @{path}: {error}");
            assert!(
                error.contains(&format!("unknown reserved annotation `@{path}`"))
                    && error.contains("Contract.terls:2:1"),
                "{mode}: {error}"
            );
        }
    }
    let nested = r#"import std.core.Unit.
trait Validate[T] { (value: T) validate(): Bool. }.
struct Owner { count: Int }.
impl Validate for Owner {
    @compiler.intrinsc
    (value: Owner) validate(): Bool -> value.count > 0.
}.
Unit.
"#;
    let rejected = run(nested, "check");
    let error = String::from_utf8_lossy(&rejected.stderr);
    assert_eq!(rejected.status.code(), Some(1), "{error}");
    assert!(
        error.contains("unknown reserved annotation `@compiler.intrinsc`")
            && error.contains("Contract.terls:5:5"),
        "{error}"
    );
    let ok = run(
        &nested.replace("compiler.intrinsc", "application.trace"),
        "run",
    );
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    for path in [
        "compiler.native",
        "compiler.intrinsic",
        "compiler.inline",
        "target.vm",
        "test",
        "benchmark",
        "pure",
    ] {
        let rejected = run(&nested.replace("compiler.intrinsc", path), "check");
        let error = String::from_utf8_lossy(&rejected.stderr);
        assert_eq!(rejected.status.code(), Some(1), "@{path}: {error}");
        assert!(
            error.contains(&format!(
                "annotation @{path} is not supported on implementation methods"
            )) && error.contains("Contract.terls:5:5"),
            "{error}"
        );
    }
}

#[test]
fn opaque_types_cannot_claim_cleanup_without_a_provider() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("Missing.terl"),
        "module probe.Missing.\n@compiler.disposable\npub opaque type Missing.\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(dir.path())
        .args(["check", "Missing.terl"])
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(
        error.contains("@compiler.disposable") && error.contains("Missing.terl:2:1"),
        "{error}"
    );
}

#[test]
fn annotation_schemas_and_uses_share_reserved_paths() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"module probe.Contract.
annotation application.trace { applies_to: function; enabled: Bool; }.
@application.trace {enabled: true}
@compiler.inline
@pure
pub identity(n: Int): Int -> n.
"#;
    for name in [
        "application.trace",
        "benchmark",
        "target.custom",
        "compiler.other",
    ] {
        fs::write(
            dir.path().join("Contract.terl"),
            source.replacen("application.trace", name, 1),
        )
        .unwrap();
        let checked = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["check", "Contract.terl"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&checked.stderr);
        if name == "application.trace" {
            assert!(checked.status.success(), "{error}");
        } else {
            assert_eq!(checked.status.code(), Some(1), "{name}: {error}");
            assert!(
                error.contains(&format!(
                    "annotation schema `@{name}` uses reserved compiler metadata namespace"
                )),
                "{error}"
            );
        }
    }
}

#[test]
fn cpp_release_requires_an_exact_worker_owned_type() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cpp_native_boundary");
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
    for (index, (ty, change, valid)) in [
        ("foreign.Owner.NativeBoundary", "", false),
        (
            "foreign.cpp_fixture.NativeBoundary.NativeBoundary",
            "",
            false,
        ),
        ("NativeBoundary", "body", false),
        ("NativeBoundary", "cpp_ignore", false),
        ("NativeBoundary", "mutable", false),
        ("NativeBoundary", "cpp_parameter", false),
        ("cpp_fixture.NativeBoundary.NativeBoundary", "", true),
        ("cpp_fixture.NativeBoundary", "", true),
        ("NativeBoundary", "", true),
    ]
    .into_iter()
    .enumerate()
    {
        let target = format!("binding-{index}");
        let mut input = original.clone();
        let release = input["modules"][0]["functions"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f["role"] == "dispose")
            .unwrap();
        release["args"][0]["ty"] = ty.into();
        match change {
            "body" => release["terlan_body"] = "Unit".into(),
            "cpp_parameter" => release["args"][0][change] = "value".into(),
            "" => {}
            key => release["args"][0][key] = true.into(),
        }
        fs::write(&manifest, serde_json::to_vec(&input).unwrap()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args([
                "bind",
                "cpp",
                "--manifest",
                "native-binding.json",
                "--out",
                &target,
            ])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.success(), valid, "{ty} {change}: {error}");
        let metadata = dir.path().join(&target).join("native/terlan-native.toml");
        if valid {
            let parsed = fs::read_to_string(metadata)
                .unwrap()
                .parse::<toml::Table>()
                .unwrap();
            let entry = &parsed["functions"]["cpp_fixture.NativeBoundary.dispose"];
            assert_eq!(
                entry["owned_input"].as_str(),
                Some("cpp_fixture.NativeBoundary.NativeBoundary")
            );
            assert_eq!(entry["visibility"].as_str(), Some("public"));
        } else {
            assert!(
                error.contains("native_bindgen.")
                    && error.contains("cpp_fixture.native_boundary.dispose"),
                "{error}"
            );
            assert!(!metadata.exists());
        }
    }
}
