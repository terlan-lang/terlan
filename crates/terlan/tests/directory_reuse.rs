//! Directory checks enforce resource budgets and recheck changed bodies.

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

#[cfg(unix)]
#[test]
fn non_unicode_budget_settings_are_not_treated_as_missing() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("src/app");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        src.join("Example.terl"),
        "module app.Example.\npub answer(): Int -> 42.\n",
    )
    .unwrap();
    let settings = [
        "TERLAN_COMPILER_MAX_RSS_MIB",
        "TERLAN_COMPILER_HARD_TIMEOUT_SECONDS",
        "TERLAN_COMPILER_PROGRESS_INTERVAL_SECONDS",
    ];
    let mut command = Command::new(env!("CARGO_BIN_EXE_terlc"));
    command
        .current_dir(root.path())
        .args(["check", "src", "--timings"]);
    for name in settings {
        command.env_remove(name);
    }
    for name in settings {
        let output = command
            .env(name, OsStr::from_bytes(&[0xff]))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{log}");
        assert!(
            log.contains(&format!(
                "error[compiler.resource_budget]: {name} must be a positive integer"
            )),
            "{log}"
        );
        command.env_remove(name);
    }
    let valid = command.output().unwrap();
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );
}

#[test]
fn invalid_coverage_root_stops_before_building_or_running_tests() {
    for paths in [
        &["tests/FirstTest.terl"][..],
        &["tests"][..],
        &["tests/FirstTest.terl", "tests/SecondTest.terl"][..],
    ] {
        let root = tempfile::tempdir().unwrap();
        let tests = root.path().join("tests");
        fs::create_dir(&tests).unwrap();
        for name in ["FirstTest", "SecondTest"] {
            fs::write(
                tests.join(format!("{name}.terl")),
                format!("module tests.{name}.\n@test\npub check(): Bool -> true.\n"),
            )
            .unwrap();
        }
        let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root.path())
            .args(["--cache-dir", "cache", "test"])
            .args(paths)
            .args([
                "--coverage-source",
                "tests/FirstTest.terl",
                "--coverage-source",
                "missing.terl",
            ])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(1), "{log}");
        assert!(
            log.contains("test.coverage.path") && log.contains("missing.terl"),
            "{log}"
        );
        assert!(!String::from_utf8_lossy(&result.stdout).contains("test check ..."));
        assert!(!root.path().join("_build").exists());
        assert!(!root.path().join("cache/native-aot").exists());
    }
}

#[test]
fn coverage_counts_unreachable_sources_for_file_and_directory_selectors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/app")).unwrap();
    fs::create_dir_all(root.join("tests/app")).unwrap();
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    fs::write(
        root.join("src/app/Used.terl"),
        "module app.Used.\npub answer(): Int -> 42.\n",
    )
    .unwrap();
    fs::write(
        root.join("src/app/Unused.terl"),
        "module app.Unused.\npub other(): Int -> 17.\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/app/UsedTest.terl"),
        "module app.UsedTest.\nimport app.Used.{answer}.\n@test\npub reads(): Bool -> answer() == 42.\n",
    )
    .unwrap();
    for selector in ["tests/app", "tests/app/UsedTest.terl"] {
        for (scope, passed, count) in [
            ("src/app/Used.terl", true, "1/1"),
            ("src/app", false, "1/2"),
        ] {
            let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(root)
                .args([
                    "--cache-dir",
                    "cache",
                    "test",
                    selector,
                    "--coverage-source",
                    scope,
                    "--coverage-threshold",
                    "100",
                ])
                .output()
                .unwrap();
            let log = format!(
                "{}{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            assert_eq!(result.status.success(), passed, "{log}");
            assert!(
                log.contains(&format!("Terlan declaration coverage: {count} ")),
                "{log}"
            );
            assert_eq!(log.contains("app.Unused.other/0"), !passed, "{log}");
        }
    }
}

#[test]
fn focused_suite_prepares_the_union_of_selected_test_imports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/app")).unwrap();
    fs::create_dir_all(root.join("tests/app")).unwrap();
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    for (name, value) in [("First", 1), ("Second", 2)] {
        fs::write(
            root.join(format!("src/app/{name}.terl")),
            format!("module app.{name}.\npub answer(): Int -> {value}.\n"),
        )
        .unwrap();
        fs::write(
            root.join(format!("tests/app/{name}Test.terl")),
            format!("module app.{name}Test.\nimport app.{name}.{{answer}}.\n@test\npub reads(): Bool -> answer() == {value}.\n"),
        ).unwrap();
    }
    fs::write(
        root.join("src/app/Outside.terl"),
        "module app.Outside.\npub broken(",
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .args([
            "--cache-dir",
            "cache",
            "test",
            "tests",
            "--coverage-source",
            "src/app/First.terl",
            "--coverage-source",
            "src/app/Second.terl",
            "--coverage-threshold",
            "100",
        ])
        .output()
        .unwrap();
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.status.success(), "{log}");
    assert!(log.contains("Terlan declaration coverage: 2/2 "), "{log}");
}

#[test]
fn format_checks_preserve_mixed_input_order_and_never_rewrite_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join("broken")).unwrap();
    let dirty = "module sample.\npub value(): Int -> 1.\n";
    let generated = "/**\n * @generated true\n * @do-not-edit true\n */\nmodule incomplete";
    let sources = [
        ("src/Z.terl", dirty),
        ("src/A.terl", dirty),
        ("src/Generated.terl", generated),
        ("broken/B.terl", "module invalid"),
        ("broken/A.terl", dirty),
        ("Last.terl", dirty),
    ];
    for (name, source) in sources {
        fs::write(root.join(name), source).unwrap();
    }
    let check = |jobs, args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .env("TERLAN_BUILD_JOBS", jobs)
            .args(["fmt", "--check"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        String::from_utf8(output.stderr).unwrap().replace('\\', "/")
    };
    let args = [
        "src",
        "missing.terl",
        "src/Generated.terl",
        "Last.terl",
        "broken",
        "Last.terl",
    ];
    let serial = check("1", &args);
    assert_eq!(check("4", &args), serial);
    let mut remaining = serial.as_str();
    for expected in [
        "would reformat: src/A.terl",
        "would reformat: src/Z.terl",
        "failed to read missing.terl",
        "src/Generated.terl",
        "would reformat: Last.terl",
        "broken/B.terl",
        "would reformat: Last.terl",
    ] {
        remaining = remaining
            .split_once(expected)
            .unwrap_or_else(|| panic!("{expected} missing from {remaining}"))
            .1;
    }
    assert_eq!(serial.matches("would reformat:").count(), 4);
    let many = vec!["Last.terl"; 257];
    assert_eq!(
        check("4", &many),
        "would reformat: Last.terl\n".repeat(many.len())
    );
    for (name, source) in sources {
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), source);
    }
}

#[test]
fn check_attributes_instantiations_to_each_source_module() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src/app");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        dir.path().join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    fs::write(
        src.join("Box.terl"),
        "module app.Box.\n\
         pub struct Box[T] { item: T }.\n\
         pub constructor Box[T] { (item: T): Box[T] -> Box {item: item} }.\n\
         pub identity[T](item: T): T -> item.\n",
    )
    .unwrap();
    fs::write(
        src.join("User.terl"),
        "module app.User.\nimport app.Box.{Box, identity}.\n\
         pub read(): Box[Int] -> Box(identity(42)).\n",
    )
    .unwrap();
    for workers in ["1", "2"] {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .env("TERLAN_BUILD_JOBS", workers)
            .args([
                "--cache-dir",
                workers,
                "check",
                "src/app/User.terl",
                "--timings",
            ])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{log}");
        let count = |module: &str, field: &str| instantiation_count(&log, module, field);
        assert!(count("app.Box", "generic_bodies=") > 0, "{log}");
        assert_eq!(count("app.User", "generic_bodies="), 0, "{log}");
        assert!(count("app.User", "generic_functions=") > 0, "{log}");
        assert!(count("app.User", "generic_constructors=") > 0, "{log}");
        for phase in ["constant-preparation", "import-maps", "type-aliases"] {
            assert!(
                log.lines().any(|line| line
                    .starts_with(&format!("terlc timing: typecheck.{phase}: "))
                    && line.contains("module=app.User")),
                "{log}"
            );
        }
    }
}

#[test]
fn shared_interfaces_keep_selected_aliases_local_and_refresh_replaced_providers() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src/app");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        dir.path().join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    fs::write(src.join("Main.terl"), "module app.Main.\nimport app.Left.{left}.\nimport app.Right.{right}.\npub pair(): {Int, String} -> {left(), right()}.\n").unwrap();
    for (consumer, provider, name, literal) in [
        ("Left", "Numbers", "left", "42"),
        ("Right", "Text", "right", "\"forty-two\""),
    ] {
        fs::write(src.join(format!("{consumer}.terl")), format!(
            "module app.{consumer}.\nimport app.{provider}.{{Payload as Local}}.\npub {name}(): Local -> {literal}.\n"
        )).unwrap();
    }
    fs::write(
        src.join("Text.terl"),
        "module app.Text.\npub type Payload = String.\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("Check.terls"),
        "import app.Main.{pair}.\nimport std.core.Unit.\nassert(pair() == {42, \"forty-two\"});\nUnit.\n",
    )
    .unwrap();
    for (ty, workers, success) in [
        ("Int", "1", true),
        ("String", "2", false),
        ("Int", "3", true),
    ] {
        fs::write(
            src.join("Numbers.terl"),
            format!("module app.Numbers.\npub type Payload = {ty}.\n"),
        )
        .unwrap();
        for args in [["check", "src/app/Main.terl"], ["run", "Check.terls"]] {
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(dir.path())
                .env("TERLAN_BUILD_JOBS", workers)
                .args(args)
                .args(["--cache-dir", "cache"])
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(i32::from(!success)), "{log}");
            if !success {
                assert!(
                    log.contains("Left.terl") && log.contains("type_mismatch"),
                    "{log}"
                );
            }
        }
    }
}

/// A generic producer at the root of a callable-field chain must not
/// be instantiated again for every combination of enclosing field calls.
#[test]
fn callable_fields_do_not_recheck_their_receiver_tree() {
    let count = |depth: usize| {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let src = root.join("src/app");
        fs::create_dir_all(&src).unwrap();
        fs::write(root.join("terlan.toml"), "[package]\nname = \"app\"\nnamespace = \"app\"\nversion = \"0.0.1\"\n[build]\nsource_roots = [\"src\"]\nartifact = \"library\"\n").unwrap();
        let owner = format!("{}T{}", "Link[".repeat(depth), "]".repeat(depth));
        fs::write(src.join("Link.terl"), format!(
            "module app.Link.\npub struct Link[T] {{ step: () -> T }}.\nkeep[T](v: T): T -> v.\npub chain[T](base: {owner}): T -> keep(base){}.\n",
            ".step()".repeat(depth)
        )).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args([
                "--cache-dir",
                "cache",
                "check",
                "src/app/Link.terl",
                "--timings",
            ])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{log}");
        instantiation_count(&log, "app.Link", "generic_functions=")
    };
    let shallow = count(2);
    let nested = count(9);
    assert!(
        shallow > 0 && nested == shallow,
        "2 links: {shallow}, 9 links: {nested}"
    );
}

fn instantiation_count(log: &str, module: &str, field: &str) -> usize {
    let prefix = format!("terlc timing: typecheck.instantiations: {module} ");
    let mut rows = log.lines().filter_map(|line| line.strip_prefix(&prefix));
    let row = rows
        .next()
        .unwrap_or_else(|| panic!("missing {prefix}: {log}"));
    assert!(rows.next().is_none(), "{log}");
    row.split_whitespace()
        .find_map(|value| value.strip_prefix(field))
        .unwrap()
        .parse::<usize>()
        .unwrap()
}
