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
        let owner = format!("{}T{}", "Link[".repeat(depth), "]".repeat(depth));
        check_generic_instantiations(format!(
            "module app.Link.\npub struct Link[T] {{ step: () -> T }}.\nkeep[T](v: T): T -> v.\npub chain[T](base: {owner}): T -> keep(base){}.\n",
            ".step()".repeat(depth)
        ))
    };
    let shallow = count(2);
    let nested = count(9);
    assert!(
        shallow > 0 && nested == shallow,
        "2 links: {shallow}, 9 links: {nested}"
    );
}

/// Extending a chain of effectful helpers must not repeatedly check an
/// unrelated generic receiver. No wall-clock threshold is involved.
#[test]
fn effect_propagation_only_rechecks_dependent_callers() {
    let count = |depth: usize| {
        let mut source = String::from(
            r#"import std.vm.Process.
import std.core.Unit.
module app.Link.
pub struct Link[T] { item: T }.
keep[T](v: T): T -> v.
(v: Link[T]) read[T](): T -> v.item.
pub read_value[T](v: Link[T]): T -> keep(v).read().
"#,
        );
        for i in 0..depth {
            source.push_str(&format!("pub link{i}(): Unit -> link{}().\n", i + 1));
        }
        source.push_str(&format!(
            "pub link{depth}(): Unit -> let _p = Process.yield_now(); Unit.\n"
        ));
        check_generic_instantiations(source)
    };
    let shallow = count(1);
    let nested = count(24);
    assert!(
        shallow > 0 && nested == shallow,
        "1 hop: {shallow}, 24 hops: {nested}"
    );
}

fn check_generic_instantiations(source: String) -> usize {
    instantiation_count(&check_link(source, None), "app.Link", "generic_functions=")
}

#[test]
fn imported_contracts_are_parsed_once_per_consumer() {
    fn parses(count: usize) -> usize {
        let provider =
            "module app.Identity.\n@pure\npub keep[T](item: T, enabled: Bool = true): T -> item.\n";
        let mut source = String::from(
            "import app.Identity.\nimport app.Identity.{keep as hold}.\nmodule app.Link.\n",
        );
        for i in 0..count {
            source.push_str(&format!(
                "@pure\npub choice{i}(flag: Bool): Bool -> Identity.keep(hold(flag)).\n"
            ));
        }
        let log = check_link(source, Some(provider));
        assert!(
            instantiation_count(&log, "app.Link", "generic_functions=") >= 2 * count,
            "{log}"
        );
        // Either worker may initialize the common receiver templates.
        // Count actual parses across the whole graph.
        instantiation_count(&log, "app.Link", "signature_parses=")
            + instantiation_count(&log, "app.Identity", "signature_parses=")
    }
    let one = parses(1);
    assert!(one > 0);
    assert_eq!(parses(64), one);
}

#[test]
fn concrete_defaults_do_not_reinstantiate_generic_calls() {
    let count = |call: &str| {
        let log = check_link(
            format!("import app.Identity.\nmodule app.Link.\npub choose(item: String): String -> {call}.\n"),
            Some("module app.Identity.\npub keep[T](item: T, enabled: Bool = true, flag: Bool = false): T -> item.\n"),
        );
        instantiation_count(&log, "app.Link", "generic_functions=")
    };
    let supplied = count("Identity.keep(item, true, false)");
    assert!(supplied > 0);
    assert_eq!(count("Identity.keep(item)"), supplied);
    assert_eq!(count("Identity.keep(item, flag = false)"), supplied);
}

#[test]
fn shared_receiver_templates_are_parsed_once_across_modules() {
    let source = "module app.Link.\npub choose(item: Bool): Bool -> item.\n";
    let baseline = check_link(source.to_owned(), None);
    let common = instantiation_count(&baseline, "app.Link", "signature_parses=");
    assert!(common > 0, "{baseline}");
    let log = check_link(
        "import app.Identity.\nmodule app.Link.\npub choose(item: Bool): Bool -> Identity.keep(item).\n".to_owned(),
        Some("module app.Identity.\npub keep[T](item: T): T -> item.\n"),
    );
    let count = |module| instantiation_count(&log, module, "signature_parses=");
    // Adding the generic provider requires parsing keep, without duplicating
    // the shared receiver declarations or suppressing inference at its use.
    assert_eq!(
        count("app.Link") + count("app.Identity"),
        common + 1,
        "{log}"
    );
    assert!(
        instantiation_count(&log, "app.Link", "generic_functions=") > 0,
        "{log}"
    );
}

fn check_link(source: String, provider: Option<&str>) -> String {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = root.join("src/app");
    fs::create_dir_all(&src).unwrap();
    fs::write(root.join("terlan.toml"), "[package]\nname = \"app\"\nnamespace = \"app\"\nversion = \"0.0.1\"\n[build]\nsource_roots = [\"src\"]\nartifact = \"library\"\n").unwrap();
    if let Some(provider) = provider {
        fs::write(src.join("Identity.terl"), provider).unwrap();
    }
    fs::write(src.join("Link.terl"), source).unwrap();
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
    log.into_owned()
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

#[test]
fn embedded_interfaces_reuse_raw_providers_without_shadowing_source_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/app")).unwrap();
    fs::create_dir_all(root.join("std/core")).unwrap();
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    fs::write(
        root.join("src/app/Probe.terl"),
        "import std.core.Unit.\nmodule app.Probe.\npub read(): Bool -> std.core.Unit.probe().\n",
    )
    .unwrap();
    let unit = root.join("std/core/Unit.terl");
    let original = include_str!("../../../std/core/Unit.terl");
    let edited = format!("{original}\npub probe(): Bool -> true.\n");
    let check = |source: &str, expected: bool| {
        fs::write(&unit, source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args([
                "--cache-dir",
                "cache",
                "check",
                "src/app/Probe.terl",
                "--timings",
            ])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), expected, "{log}");
        if !expected {
            assert!(log.contains("probe"), "{log}");
        }
        log.into_owned()
    };
    let cold = check(&edited, true);
    let warm = check(&format!("{edited}pub extra(): Bool -> true.\n"), true);
    check(original, false);
    check(&edited, true);
    let count = |log: &str, field: &str| {
        log.lines()
            .find(|line| line.contains("frontend.provider-cache: embedded-standard:"))
            .and_then(|line| {
                line.split_whitespace()
                    .find_map(|part| part.strip_prefix(field))
            })
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or_else(|| panic!("{log}"))
    };
    assert!(count(&cold, "shared=") > 0, "{cold}");
    assert!(count(&cold, "misses=") > 0, "{cold}");
    assert_eq!(count(&warm, "misses="), 0, "{warm}");
    assert!(count(&warm, "hits=") > 0, "{warm}");
}
