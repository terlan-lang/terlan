use super::resolve;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "terlan-rust-owners-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn resolve(&self, changed: &[&str], inventory: &str) -> Result<Vec<String>, String> {
        let paths = changed
            .iter()
            .map(|path| self.0.join(path).display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        resolve(&self.0.join("lib.rs"), &paths, inventory)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn aliases_partitions_and_parent_selection_follow_declarations() {
    let fixture = Fixture::new();
    fixture.write("lib.rs", "mod api;");
    fixture.write("api.rs", "#[path = \"unrelated_test.rs\"] mod tests;");
    fixture.write(
        "unrelated_test.rs",
        "#[path = \"parts/part_1_test.rs\"] mod part_1;",
    );
    fixture.write("parts/part_1_test.rs", "#[test] fn works() {}");
    let inventory = "api::tests::part_1::works: test\n";
    assert_eq!(
        fixture
            .resolve(&["parts/part_1_test.rs"], inventory)
            .unwrap(),
        ["api::tests::part_1::"]
    );
    assert_eq!(
        fixture
            .resolve(
                &[
                    "unrelated_test.rs",
                    "parts/part_1_test.rs",
                    "unrelated_test.rs"
                ],
                inventory
            )
            .unwrap(),
        ["api::tests::"]
    );
}

#[test]
fn inline_modules_includes_and_item_wrappers_retain_namespaces() {
    let fixture = Fixture::new();
    fixture.write(
        "lib.rs",
        "wrapper! { mod api { #[path = \"owner.rs\"] mod r#type; } }",
    );
    fixture.write("api/owner.rs", "include!(\"checks.rs\");");
    fixture.write("api/checks.rs", "#[test] fn works() {}");
    assert_eq!(
        fixture
            .resolve(&["api/checks.rs"], "api::type::works: test\n")
            .unwrap(),
        ["api::type::"]
    );
}

#[test]
fn removed_files_skip_but_existing_uncompiled_files_fail() {
    let fixture = Fixture::new();
    fixture.write("lib.rs", "mod checks;");
    fixture.write("checks.rs", "#[test] fn works() {}");
    fixture.write("orphan.rs", "");
    assert!(fixture.resolve(&["deleted.rs"], "").unwrap().is_empty());
    assert!(fixture
        .resolve(&["checks.rs"], "other::works: test\n")
        .unwrap_err()
        .contains("no compiled test owner"));
    assert!(fixture
        .resolve(&["orphan.rs"], "checks::works: test\n")
        .is_err());
}

#[test]
fn malformed_source_and_cycles_fail_closed() {
    let fixture = Fixture::new();
    fixture.write("lib.rs", "mod broken;");
    fixture.write("broken.rs", "fn (");
    assert!(fixture
        .resolve(&["broken.rs"], "broken::works: test\n")
        .is_err());
    fixture.write("broken.rs", "#[path = \"lib.rs\"] mod cycle;");
    assert!(fixture
        .resolve(&["broken.rs"], "broken::works: test\n")
        .unwrap_err()
        .contains("cyclic"));
}

#[test]
fn explicit_path_modules_resolve_children_beside_the_selected_file() {
    let fixture = Fixture::new();
    fixture.write("lib.rs", r#"#[path = "http/hooks.rs"] mod lifecycle;"#);
    fixture.write("http/hooks.rs", "mod checks;");
    fixture.write("http/checks.rs", "#[test] fn works() {}");
    fixture.write("http/hooks/checks.rs", "#[test] fn unrelated() {}");
    let inventory = "lifecycle::checks::works: test\n";
    assert_eq!(
        fixture.resolve(&["http/checks.rs"], inventory).unwrap(),
        ["lifecycle::checks::"]
    );
    assert!(fixture
        .resolve(&["http/hooks/checks.rs"], inventory)
        .is_err());
}
