use super::*;

fn missing_candidate(root: &str) -> TestNativeHelperCandidate {
    TestNativeHelperCandidate {
        source_roots: vec![PathBuf::from(root)],
        helper_env: "TERLAN_UNUSED_NATIVE_HELPER".to_string(),
        provider: TestNativeProvider::Source(SourceHelper {
            helper: "unused-native-helper".to_string(),
            features: Vec::new(),
            crate_dir: std::env::temp_dir().join("terlan-unused-native-helper-must-not-build"),
        }),
    }
}

#[test]
fn unreachable_native_helpers_are_not_materialized() {
    let dependency = missing_candidate("unused.native");
    let reachable = [Path::new("unused.native_extra/application/Main.terl")];
    assert_eq!(
        build_reachable_test_native_helpers(&[dependency], &reachable, false).unwrap(),
        Vec::<(String, PathBuf)>::new()
    );
}

#[test]
fn reachable_native_helpers_require_their_provider_manifest() {
    let dependency = missing_candidate("used.native");
    let reachable = [Path::new("used.native/Frame.terl")];
    let error = build_reachable_test_native_helpers(&[dependency], &reachable, false)
        .expect_err("reachable native provider must be materialized");
    assert!(error.contains("manifest is missing"), "{error}");
}

#[test]
fn reachable_native_helpers_refresh_existing_binary_after_source_changes() {
    let fixture = tempfile::tempdir().expect("create native helper fixture");
    let crate_dir = fixture.path().join("native");
    std::fs::create_dir_all(crate_dir.join("src")).expect("create helper source directory");
    std::fs::write(
        crate_dir.join("Cargo.toml"),
        "[package]\nname = \"refresh-native-helper\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[[bin]]\nname = \"refresh-native-helper\"\npath = \"src/main.rs\"\n",
    )
    .expect("write helper manifest");
    let source = crate_dir.join("src/main.rs");
    std::fs::write(&source, "fn main() { println!(\"first\"); }\n")
        .expect("write first helper source");
    let dependency = TestNativeHelperCandidate {
        source_roots: vec![PathBuf::from("refresh")],
        helper_env: "TERLAN_REFRESH_TEST_NATIVE_BOUNDARY_HELPER_PATH".to_string(),
        provider: TestNativeProvider::Source(SourceHelper {
            helper: "refresh-native-helper".to_string(),
            features: Vec::new(),
            crate_dir,
        }),
    };
    let reachable = [Path::new("refresh/Frame.terl")];

    let first =
        build_reachable_test_native_helpers(std::slice::from_ref(&dependency), &reachable, false)
            .expect("build first helper");
    let helper = &first[0].1;
    let output = std::process::Command::new(helper)
        .output()
        .expect("run first helper");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "first\n");

    std::fs::write(&source, "fn main() { println!(\"second-version\"); }\n")
        .expect("write second helper source");
    let second = build_reachable_test_native_helpers(&[dependency], &reachable, false)
        .expect("refresh existing helper");
    let output = std::process::Command::new(&second[0].1)
        .output()
        .expect("run refreshed helper");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "second-version\n");
}

#[test]
fn native_helper_reuse_line_is_bounded_and_exact() {
    let reuse = NativeHelperReuse {
        candidates: 6,
        reachable: 5,
        skipped: 1,
        environment: 2,
        cargo_reused: 2,
        cargo_built: 1,
    };
    assert_eq!(
        reuse.line(),
        "terlc native-aot: helpers: candidates=6 reachable=5 skipped=1 environment-reused=2 cargo-reused=2 cargo-built=1"
    );
}

#[test]
fn cargo_helper_artifacts_report_reuse_and_rebuilds() {
    let fresh = br#"{"reason":"compiler-artifact","target":{"name":"helper"},"executable":"/tmp/helper","fresh":true}"#;
    let rebuilt = br#"{"reason":"compiler-artifact","target":{"name":"helper"},"executable":"/tmp/helper","fresh":false}"#;
    let library = br#"{"reason":"compiler-artifact","target":{"name":"helper"},"executable":null,"fresh":true}"#;
    assert_eq!(cargo_helper_was_fresh(fresh, "helper"), Some(true));
    assert_eq!(cargo_helper_was_fresh(rebuilt, "helper"), Some(false));
    assert_eq!(cargo_helper_was_fresh(library, "helper"), None);
    assert_eq!(cargo_helper_was_fresh(b"not json", "helper"), None);
}

#[test]
fn implicit_namespace_only_activates_helpers_for_owned_sources() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let dep = dir.path().join("item-provider");
    fs::create_dir_all(app.join("src")).unwrap();
    for root in ["src", "extra"] {
        fs::create_dir_all(dep.join(root)).unwrap();
    }
    fs::write(
        app.join("terlan.toml"),
        r#"
[package]
name = "app"
version = "0.1.0"
[build]
source_roots = ["src"]
[dependencies]
item-provider = { path = "../item-provider" }
"#,
    )
    .unwrap();
    fs::write(
        dep.join("terlan.toml"),
        r#"
[package]
name = "item-provider"
version = "0.1.0"
[build]
source_roots = ["src", "extra"]
artifact = "library"
[native.rust]
crate = "item_provider"
path = "native"
helper = "items-helper"
helper_env = "TERLAN_TEST_MISSING_ITEMS_HELPER"
"#,
    )
    .unwrap();
    let manifest = project_manifest::read_project_manifest(&app.join("terlan.toml")).unwrap();
    let deps = resolve_project_test_dependencies(&app, &manifest).unwrap();
    let select = |source: &Path| {
        build_reachable_test_native_helpers(&deps.native_helper_candidates, &[source], false)
    };
    assert!(select(&app.join("src/app/Main.terl")).unwrap().is_empty());
    let owner = dep.canonicalize().unwrap();
    for root in ["src", "extra"] {
        let error = select(&owner.join(root).join("item_provider/Items.terl")).unwrap_err();
        assert!(
            error.contains("items-helper") && error.contains("manifest is missing"),
            "{error}"
        );
    }
}
