//! Directory interface reuse must never suppress checking a changed body.

use std::{fs, process::Command};

#[test]
fn edit_local_provider_and_recheck_its_consumers_only_when_needed() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("src/app");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("User.terl"),
        "module app.User.\nimport app.Provider.{add}.\npub user(x: Int): Int -> add(x).\n",
    )
    .unwrap();
    let check = |body: &str, success: bool, reuse: bool, modules: &[&str]| {
        fs::write(
            src.join("Provider.terl"),
            format!("module app.Provider.\npub add(x: Int): {body}.\n"),
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root.path())
            .args(["check", "src", "--timings", "--trace-invalidation"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stderr);
        assert_eq!(
            result.status.code(),
            Some(if success { 0 } else { 1 }),
            "{log}"
        );
        let timing = log
            .lines()
            .find(|line| line.contains("check.interfaces:"))
            .unwrap();
        assert_eq!(timing.contains(" loaded=0 "), reuse, "{timing}");
        let trace = String::from_utf8_lossy(&result.stdout);
        let checked = trace
            .lines()
            .filter_map(|line| line.strip_prefix("RECHECK "))
            .collect::<Vec<_>>();
        assert_eq!(checked, modules, "{trace}");
        if !success {
            assert!(log.contains("type_mismatch"), "{log}");
        }
    };
    let both = &["app.Provider", "app.User"];
    check("Int -> x + 1", true, false, both);
    check("Int -> x + 2", true, true, &["app.Provider"]);
    for _ in 0..2 {
        check("Int -> \"invalid\"", false, true, &["app.Provider"]);
    }
    check("Int -> x + 2", true, true, &[]);
    check("String -> \"changed\"", false, false, both);
}
