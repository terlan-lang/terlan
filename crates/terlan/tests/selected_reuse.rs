//! Exercise selected-file reuse through the compiler executable.

use std::{fs, path::Path, process::Command};

fn package() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src/app");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        dir.path().join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    fs::write(
        src.join("Main.terl"),
        "module app.Main.\nimport app.Helper.{answer}.\npub run(): Int -> answer().\n",
    )
    .unwrap();
    fs::write(
        src.join("Helper.terl"),
        "module app.Helper.\nimport app.Provider.{value}.\npub answer(): Int -> value().\n",
    )
    .unwrap();
    provider(dir.path(), "42", "");
    dir
}

fn provider(root: &Path, body: &str, extra: &str) {
    fs::write(
        root.join("src/app/Provider.terl"),
        format!("module app.Provider.\npub value(): Int -> {body}.\n{extra}"),
    )
    .unwrap();
}

fn check(root: &Path, flags: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .args([
            "--timings",
            "--cache-dir",
            "cache",
            "check",
            "src/app/Main.terl",
        ])
        .args(flags)
        .output()
        .unwrap();
    let log = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    assert_eq!(output.status.code(), Some(i32::from(!success)), "{log}");
    log
}

#[test]
fn unchanged_checks_skip_lowering_but_manifest_and_trace_outputs_remain_live() {
    let dir = package();
    let root = dir.path();
    let manifest = ["--emit-phase-manifest", "report.json"];
    let cold = check(root, &manifest, true);
    assert!(
        cold.contains("check.selected: reused=0 checking=3"),
        "{cold}"
    );
    let report = root.join("report.json");
    let expected = fs::read(&report).unwrap();
    fs::remove_file(&report).unwrap();
    let warm = check(root, &[], true);
    assert!(
        warm.contains("check.selected: reused=3 checking=0"),
        "{warm}"
    );
    assert!(
        warm.contains(" loaded=0 ") && !warm.contains("frontend.typecheck:"),
        "{warm}"
    );
    let replay = check(root, &manifest, true);
    assert!(
        replay.contains("check.selected: reused=2 checking=1"),
        "{replay}"
    );
    assert_eq!(fs::read(report).unwrap(), expected);
    let trace = check(root, &["--trace-invalidation"], true);
    for name in ["Main", "Helper", "Provider"] {
        assert!(trace.contains(&format!("CHECK app.{name}")), "{trace}");
    }
    let pure = check(root, &["--native-policy", "pure"], true);
    assert!(
        pure.contains("check.selected: reused=0 checking=3"),
        "{pure}"
    );
}

#[test]
fn unchanged_signatures_cannot_hide_broken_or_missing_transitive_bodies() {
    let dir = package();
    let root = dir.path();
    check(root, &[], true);
    provider(root, "\"bad\"", "");
    for _ in 0..2 {
        let log = check(root, &["--emit-phase-manifest", "report.json"], false);
        assert!(log.contains("type_mismatch"), "{log}");
        let report = fs::read_to_string(root.join("report.json")).unwrap();
        assert!(report.contains("Provider.terl"), "{report}");
    }
    provider(root, "41", "");
    let changed = check(root, &[], true);
    assert!(
        changed.contains("frontend.typecheck:") && changed.contains("Provider.terl"),
        "{changed}"
    );
    fs::remove_file(root.join("src/app/Provider.terl")).unwrap();
    check(root, &[], false);
    provider(root, "42", "");
    check(root, &[], true);
    let schema = root.join("schema.snapshot.json");
    fs::write(&schema, "{}").unwrap();
    for _ in 0..2 {
        let log = check(root, &[], false);
        assert!(log.contains("snapshot"), "{log}");
    }
    fs::remove_file(schema).unwrap();
    check(root, &[], true);
}

#[test]
fn warnings_are_recomputed_for_each_diagnostic_format() {
    let dir = package();
    let root = dir.path();
    provider(
        root,
        "42",
        "pub partial({true, _}: {Bool, Bool}): Bool -> true.\n",
    );
    let first = check(root, &[], true);
    assert!(first.contains("non-exhaustive function partial"), "{first}");
    let next = check(root, &["--diagnostic-format", "json"], true);
    assert!(next.contains("non-exhaustive function partial"), "{next}");
    assert!(
        next.contains("check.selected: reused=2 checking=1"),
        "{next}"
    );
}

#[test]
fn rechecks_changed_and_missing_external_interfaces_with_and_without_reports() {
    let dir = package();
    let root = dir.path();
    let source = root.join("std/example/Source.terl");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(
        root.join("src/app/Main.terl"),
        "module app.Main.\nimport std.example.Source.{fetch}.\npub run(): Int -> fetch().\n",
    )
    .unwrap();
    let valid = "module std.example.Source.\npub fetch(): Int -> 1.\n";
    fs::write(&source, valid).unwrap();
    check(root, &[], true);
    let warm = check(root, &[], true);
    assert!(
        warm.contains("check.selected: reused=1 checking=0"),
        "{warm}"
    );
    fs::write(
        &source,
        "module std.example.Source.\npub fetch(): String -> \"invalid\".\n",
    )
    .unwrap();
    let rejected = check(root, &[], false);
    assert!(
        rejected.contains("type_mismatch") && rejected.contains("reason=providers"),
        "{rejected}"
    );
    fs::remove_file(&source).unwrap();
    let missing = check(root, &["--emit-phase-manifest", "report.json"], false);
    assert!(missing.contains("module_import"), "{missing}");
    fs::write(&source, valid).unwrap();
    check(root, &[], true);
}
