//! Exercise the real compiler process so stack exhaustion cannot hide in a
//! larger Rust test harness thread or pass as an expected diagnostic.
use std::fmt::Write as _;
use std::process::Command;

#[test]
fn sequential_bindings_do_not_consume_the_source_nesting_budget() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ChainTest.terl");
    let run = |source: &str| {
        std::fs::write(&file, source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .env_remove("RUST_MIN_STACK")
            .args([
                "test",
                "ChainTest.terl",
                "--coverage",
                "--coverage-threshold",
                "100",
            ])
            .output()
            .unwrap();
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.code(), report)
    };
    let mut source=String::from("module probe.ChainTest.\nimport std.core.Option.{Some}.\n@test\npub ordered(): Bool ->\n    when {\n        Some(x1) <- Some(1)");
    for n in 2..=1024 {
        write!(source, ";\n        Some(x{n}) <- Some(x{} + 1)", n - 1).unwrap();
    }
    source.push_str("\n    } else { _ -> false };\n    x1024 == 1024.\n");
    let (status, report) = run(&source);
    assert_eq!(status, Some(0), "{report}");
    assert!(report.contains("test ordered ... ok"), "{report}");

    let nested = (0..65).fold("true".to_owned(), |body, _| {
        format!("case true {{ true -> {body}; false -> false }}")
    });
    let (status, report) = run(&format!(
        "module probe.ChainTest.\n@test\npub nested(): Bool -> {nested}.\n"
    ));
    assert_eq!(status, Some(1), "{report}");
    assert!(report.contains("source nesting depth"), "{report}");
}
