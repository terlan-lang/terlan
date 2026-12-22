//! A project check must validate the implementation behind an imported signature.

use std::{fs, process::Command};

#[test]
fn script_checks_revalidate_imported_bodies_before_reporting_success() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = root.join("src/example");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        root.join("terlan.toml"),
        r#"[package]
name = "ticket"
namespace = "example"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "terlan-vm"
"#,
    )
    .unwrap();
    fs::write(
        src.join("Owner.terl"),
        r#"module example.Owner.
pub struct Ticket { id: Int, }.
pub constructor Ticket {
    (id: Int): Ticket -> Ticket { id: id }
}.
"#,
    )
    .unwrap();
    let set_body = |body: &str| {
        fs::write(src.join("Consumer.terl"), format!(
            "module example.Consumer.\nimport example.Owner.{{Ticket}}.\npub issue(): Ticket -> {body}.\n"
        )).unwrap();
    };
    fs::write(
        src.join("Desk.terl"),
        r#"module example.Desk.
import example.Consumer.{issue}.
import example.Owner.{Ticket}.
pub ready(): Bool -> issue() == Ticket(3).
"#,
    )
    .unwrap();
    fs::write(
        root.join("Check.terls"),
        "import example.Desk.{ready}.\nimport std.core.Unit.\nassert(ready());\nUnit.\n",
    )
    .unwrap();
    let invoke = |args: &[&str], expected: i32| {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args(args)
            .arg("--cache-dir")
            .arg(root.join("cache"))
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(expected), "{args:?}: {stderr}");
        if expected != 0 {
            assert!(
                stderr.contains("Consumer.terl:3:")
                    && stderr.contains("cannot raw-construct imported struct example.Owner.Ticket"),
                "{args:?}: {stderr}"
            );
        }
    };
    set_body("Ticket(3)");
    invoke(&["check", "Check.terls"], 0);
    invoke(&["run", "Check.terls"], 0);

    // Keep every public signature and the already checked script unchanged.
    set_body("Ticket {id: 3}");
    invoke(&["check", "Check.terls"], 1);
    invoke(&["check", "src/example/Desk.terl"], 1);
    invoke(
        &[
            "check",
            "Check.terls",
            "--emit-phase-manifest",
            "report.json",
        ],
        1,
    );
    assert!(fs::read_to_string(root.join("report.json"))
        .unwrap()
        .contains("Consumer.terl"));
    invoke(&["check", "src"], 1);
    invoke(&["run", "Check.terls"], 1);

    set_body("Ticket(3)");
    fs::write(
        src.join("Unused.terl"),
        "module example.Unused.\npub invalid(): Int -> missing().\n",
    )
    .unwrap();
    invoke(
        &[
            "check",
            "Check.terls",
            "--emit-phase-manifest",
            "report.json",
        ],
        0,
    );
    assert!(fs::read_to_string(root.join("report.json"))
        .unwrap()
        .contains("Check.terls"));
    invoke(
        &[
            "check",
            "Check.terls",
            "src/example/Desk.terl",
            "--emit-phase-manifest",
            "phases",
        ],
        0,
    );
    let phases = root.join("phases");
    assert!(phases.join("Check.phase-manifest.json").is_file());
    assert!(phases.join("example.Desk.phase-manifest.json").is_file());
    assert_eq!(fs::read_dir(phases).unwrap().count(), 2);
}

#[test]
fn explicit_report_records_parse_failures_before_project_checking() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"broken\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    fs::write(
        root.join("Broken.terls"),
        "import std.core.Unit.\nlet = bad;\nUnit.\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .args([
            "check",
            "Broken.terls",
            "--emit-phase-manifest",
            "report.json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("report.json")).unwrap()).unwrap();
    let phases = report["phases"].as_array().unwrap();
    let phase = |name: &str| phases.iter().find(|p| p["name"] == name).unwrap();
    assert_eq!(phase("parse")["status"], "error");
    assert_eq!(phase("parse")["diagnostics"][0]["code"], "parse_error");
    assert_eq!(phase("core")["status"], "skipped");
}

#[test]
fn nested_and_standalone_checks_require_the_same_transitive_provider() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("app");
    let staged = parent.join(".stage");
    let standalone = dir.path().join("standalone");
    let provider = "vendor/dep/src/dep/auth/Auth.terl";
    let auth = "module dep.auth.Auth.\npub credential(input: String): String -> input.\n";
    for root in [&parent, &staged, &standalone] {
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write(
            "terlan.toml",
            r#"[package]
name = "app"
namespace = "app"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "terlan-vm"
[dependencies]
dep = { path = "vendor/dep" }
"#,
        );
        write(
            "vendor/dep/terlan.toml",
            r#"[package]
name = "dep"
namespace = "dep"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "library"
"#,
        );
        write("src/app/Main.terl", "module app.Main.\nimport dep.console.Deployment.\npub use_input(input: String): String -> Deployment.read(input).\n");
        write("vendor/dep/src/dep/console/Deployment.terl", "module dep.console.Deployment.\nimport dep.auth.Auth.\npub read(input: String): String -> Auth.credential(input).\n");
        write(provider, auth);
        if root != &parent {
            fs::remove_file(root.join(provider)).unwrap();
        }
    }

    let check = |root: &std::path::Path, missing: bool| {
        for input in ["src/app/Main.terl", "."] {
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(root)
                .args(["check", input, "--cache-dir", "cache"])
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                output.status.code(),
                Some(i32::from(missing)),
                "{root:?} {input}: {stderr}"
            );
            if missing {
                assert!(
                    stderr.contains("Deployment.terl:2:")
                        && stderr.contains("cannot resolve module `dep.auth.Auth`"),
                    "{root:?} {input}: {stderr}"
                );
            }
        }
    };
    for root in [&staged, &standalone] {
        check(root, true);
        fs::write(root.join(provider), auth).unwrap();
        check(root, false);
        fs::remove_file(root.join(provider)).unwrap();
        check(root, true);
    }
    check(&parent, false);
}

#[test]
fn shared_cache_only_exposes_current_sources_and_reachable_providers() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    for package in ["alpha", "beta"] {
        let project = dir.path().join(package);
        let src = project.join("src").join(package);
        fs::create_dir_all(&src).unwrap();
        fs::write(
            project.join("terlan.toml"),
            format!(
                r#"[package]
name = "{package}"
namespace = "{package}"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "library"
"#
            ),
        )
        .unwrap();
        fs::write(
            src.join("States.terl"),
            format!(
                r#"module {package}.States.
pub type ReadyTag = Atom["ready"].
pub ready(): ReadyTag -> Atom["ready"].
"#
            ),
        )
        .unwrap();
    }
    let invoke = |project: &str, args: &[&str], conflict: Option<&str>| {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path().join(project))
            .arg("--cache-dir")
            .arg(&cache)
            .args(args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(i32::from(conflict.is_some())),
            "{project} {args:?}: {stderr}"
        );
        if let Some(owner) = conflict {
            assert!(
                stderr.contains("duplicate_atom_alias")
                    && stderr.contains(owner)
                    && stderr.contains("beta.States.ReadyTag"),
                "{stderr}"
            );
        }
    };
    invoke("alpha", &["check", "src"], None);
    invoke("beta", &["check", "src/beta/States.terl"], None);
    invoke("beta", &["check", "src"], None);
    invoke("alpha", &["check", "src"], None);
    let beta = dir.path().join("beta");
    fs::write(beta.join("Check.terls"),
        "import beta.States.{ready}.\nimport std.core.Unit.\nassert(ready() == Atom[\"ready\"]);\nUnit.\n").unwrap();
    invoke("beta", &["run", "Check.terls"], None);

    let sibling = beta.join("src/beta/Other.terl");
    fs::write(
        &sibling,
        r#"module beta.Other. pub type AlsoReady = Atom["ready"]."#,
    )
    .unwrap();
    invoke("beta", &["check", "src"], Some("beta.Other.AlsoReady"));
    fs::remove_file(sibling).unwrap();
    invoke("beta", &["check", "src"], None);
}

#[test]
fn parent_exports_keep_constructor_visibility_in_single_file_checks() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("provider.terl"),
        "module provider.\npub struct Point { x: Int }.\npub origin(): Point -> Point { x: 0 }.\n",
    )
    .unwrap();
    for (import, expr, allowed) in [
        ("provider.Point", "Point { x: 1 }", false),
        ("provider.{Point}", "Point { x: 1 }", false),
        ("provider.{Point as Position}", "Position { x: 1 }", false),
        ("provider.{origin}", "origin()", true),
        ("provider.Point", "Point { x: 1 }", false),
    ] {
        fs::write(
            dir.path().join("client.terl"),
            format!("module client.\nimport {import}.\npub value(): Dynamic -> {expr}.\n"),
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["check", "client.terl", "--cache-dir", "cache"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert_eq!(
            result.status.code(),
            Some(i32::from(!allowed)),
            "{import}: {error}"
        );
        if !allowed {
            assert!(
                error.contains("cannot raw-construct imported struct provider.Point"),
                "{import}: {error}"
            );
        }
    }
}

/// Import discovery runs before ordinary type checking. A malformed provider
/// must identify the same token even when the script and import edges are warm.
#[test]
fn import_discovery_reports_the_original_parser_span() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = |path: &str, source: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    };
    let manifest = r#"[package]
name = "app"
namespace = "app"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "terlan-vm"
"#;
    write("terlan.toml", manifest);
    fs::create_dir(root.join("src")).unwrap();
    write(
        "Check.terls",
        "import app.Desk.{ready}.\nimport std.core.Unit.\nassert(ready());\nUnit.\n",
    );
    let invoke = |args: &[&str], format: &str, expected: i32| {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args(args)
            .args([
                "--diagnostic-format",
                format,
                "--color",
                "never",
                "--cache-dir",
                "cache",
            ])
            .output()
            .unwrap();
        let diagnostic = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert_eq!(
            output.status.code(),
            Some(expected),
            "{args:?}: {diagnostic}"
        );
        diagnostic
    };
    let assert_span = |args: &[&str], file: &str, source: &str, column: usize| {
        let diagnostic = invoke(args, "text", 1);
        let location = format!("{}:2:{column}", file.rsplit('/').next().unwrap());
        let line = source.lines().nth(1).unwrap();
        assert!(
            diagnostic.contains("error[parse_error]")
                && diagnostic.contains(&location)
                && diagnostic.contains(line)
                && diagnostic.contains(&format!("| {}^^^^^", " ".repeat(column - 1))),
            "{args:?}: {diagnostic}"
        );
        let diagnostic = invoke(args, "json", 1);
        let report: serde_json::Value =
            serde_json::from_str(&diagnostic).unwrap_or_else(|_| panic!("{args:?}: {diagnostic}"));
        let start = source.find("after").unwrap();
        assert_eq!(report["kind"], "parse_error");
        assert_eq!(report["start"], start);
        assert_eq!(report["end"], start + "after".len());
        assert_eq!(
            root.join(report["path"].as_str().unwrap())
                .canonicalize()
                .unwrap(),
            root.join(file).canonicalize().unwrap()
        );
    };

    let script = "import std.core.Unit.\nlet after = 1;\nUnit.\n";
    write("Broken.terls", script);
    for command in ["check", "run", "build"] {
        assert_span(&[command, "Broken.terls"], "Broken.terls", script, 5);
    }
    assert_span(
        &["build", "Broken.terls", "--target", "terlan-vm"],
        "Broken.terls",
        script,
        5,
    );

    for (namespace, file) in [
        ("app", "src/app/Consumer.terl"),
        ("dep", "vendor/dep/src/dep/Consumer.terl"),
    ] {
        if namespace == "dep" {
            fs::remove_file(root.join("src/app/Consumer.terl")).unwrap();
            write(
                "terlan.toml",
                &format!("{manifest}[dependencies]\ndep = {{ path = \"vendor/dep\" }}\n"),
            );
            write(
                "vendor/dep/terlan.toml",
                &manifest
                    .replace("app", "dep")
                    .replace("terlan-vm", "library"),
            );
        }
        write("src/app/Desk.terl", &format!("module app.Desk.\nimport {namespace}.Consumer.{{issue}}.\npub ready(): Bool -> issue(3) == 3.\n"));
        let source =
            format!("module {namespace}.Consumer.\npub issue(after: Int): Int -> after.\n");
        write(file, &source.replace("after", "input"));
        invoke(&["run", "Check.terls"], "text", 0);
        write(file, &source);
        for args in [
            &["check", file][..],
            &["check", "Check.terls"],
            &["check", "."],
            &["run", "Check.terls"],
            &["build", "Check.terls"],
            &["--incremental", "build", "Check.terls"],
            &["build", "."],
            &["build", ".", "--target", "terlan-vm"],
        ] {
            assert_span(args, file, &source, 11);
        }
    }
}

fn owner_client_packages() -> (tempfile::TempDir, std::path::PathBuf) {
    client_project(&["owner", "client"])
}

fn client_project(packages: &[&str]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("client");
    for &package in packages {
        let root = dir.path().join(package);
        fs::create_dir_all(root.join("src").join(package)).unwrap();
        let dependency = if package == "client" && packages.contains(&"owner") {
            "[dependencies]\nowner = { path = \"../owner\" }\n"
        } else {
            ""
        };
        fs::write(
            root.join("terlan.toml"),
            format!(
                r#"[package]
name = "{package}"
namespace = "{package}"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "library"
{dependency}"#
            ),
        )
        .unwrap();
    }
    fs::write(
        app.join("Check.terls"),
        "import client.Use.{answer}.\nimport std.core.Unit.\nassert(answer() == 42);\nUnit.\n",
    )
    .unwrap();

    (dir, app)
}

fn run_client(app: &std::path::Path, valid: bool, context: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(app)
        .args(["run", "Check.terls", "--cache-dir", "cache"])
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(i32::from(!valid)),
        "{context}: {error}"
    );
    error.into_owned()
}

#[test]
fn imported_generic_layout_does_not_grant_raw_construction() {
    let (dir, app) = owner_client_packages();
    fs::write(
        dir.path().join("owner/src/owner/Types.terl"),
        r#"module owner.Types.
pub struct Tagged[T] { tag: T, value: Int }.
pub constructor Tagged[T] {
    (tag: T, value: Int): Tagged[T] -> Tagged { tag: tag, value: value + 1 }
}.
"#,
    )
    .unwrap();
    // Warm the same package interface with both constructor forms. The
    // consumer may read the exported fields but cannot bypass the increment.
    for (name, body, valid) in [
        ("Tagged", "Tagged[Int](1, seed.value)", true),
        ("Tagged", "Tagged {tag: 1, value: seed.value}", false),
        (
            "Tagged as Label",
            "let copy = Label {tag: 1, value: seed.value}; copy",
            false,
        ),
        ("Tagged", "Tagged(1, seed.value)", true),
    ] {
        let local = name.split_whitespace().last().unwrap();
        fs::write(
            app.join("src/client/Use.terl"),
            format!(
                r#"import owner.Types.{{{name}}}.
module client.Use.
make(seed: {local}[Bool]): {local}[Int] -> {body}.
pub answer(): Int -> make({local}(true, 40)).value.
"#
            ),
        )
        .unwrap();
        let error = run_client(&app, valid, body);
        if !valid {
            assert!(
                error.contains("cannot raw-construct imported struct owner.Types.Tagged"),
                "{body}: {error}"
            );
        }
    }
}

#[test]
fn fixed_array_extents_survive_calls_across_package_interfaces() {
    let (dir, app) = owner_client_packages();
    let declaration = "pair[const N: Int](a: Array[N, Int], b: Array[N, Int]): Array[N, Int] -> b.";
    fs::write(
        dir.path().join("owner/src/owner/Types.terl"),
        format!("module owner.Types.\npub {declaration}\npub fixed(a: Array[2, Int]): Array[2, Int] -> a.\n"),
    ).unwrap();
    fs::write(
        dir.path().join("owner/src/owner/Shadow.terl"),
        "module owner.Shadow.\npub opaque type Array[T].\npub seed(): Int -> 42.\n",
    )
    .unwrap();
    for (head, call, mismatch) in [
        ("import owner.Shadow.{seed}.", "#[seed(), 43]", false),
        (
            "import owner.Shadow.{seed}.\nimport owner.Types.{pair}.",
            "pair(#[1, 2], #[seed(), 43])",
            false,
        ),
        ("", "pair[2](#[1, 2], #[42, 43])", false),
        (
            "import owner.Types.{pair}.",
            "pair(#[1, 2], #[42, 43])",
            false,
        ),
        (
            "import owner.Types.{pair}.",
            "pair[2](#[1, 2], #[42, 43])",
            false,
        ),
        ("import owner.Types.{fixed}.", "fixed(#[42, 43])", false),
        ("import owner.Types.{pair}.", "pair(#[1, 2], #[42])", true),
        ("", "pair(#[1, 2], #[42])", true),
    ] {
        let local = if head.is_empty() { declaration } else { "" };
        fs::write(
            app.join("src/client/Use.terl"),
            format!("{head}\nmodule client.Use.\n{local}\npub answer(): Int ->\n    let values = {call};\n    values[0].\n"),
        ).unwrap();
        let error = run_client(&app, !mismatch, &format!("{head} {call}"));
        if mismatch {
            assert_eq!(error.matches("error[").count(), 1, "{head} {call}: {error}");
            for expected in ["Use.terl:5:32", "Array[2, Int]", "Array[1, Int]"] {
                assert!(error.contains(expected), "{head} {call}: {error}");
            }
        }
    }
}

#[test]
fn imported_record_fields_keep_array_identity_and_width() {
    for provider in ["client", "owner"] {
        let (dir, app) = if provider == "client" {
            client_project(&["client"])
        } else {
            owner_client_packages()
        };
        let source = dir
            .path()
            .join(format!("{provider}/src/{provider}/Row.terl"));
        fs::write(
            app.join("src/client/Use.terl"),
            format!(
                r#"import {provider}.Row.{{Row, create, first}}.
module client.Use.
projected(row: Row): Int -> let values = row.values; values[0].
matches(row: Row): Bool -> row.values == #[42, 9].
pub answer(): Int ->
    let row = create(9);
    if {{
        matches(row) and not matches(create(8)) and row.first() == 42 -> projected(row);
        _ -> 0
    }}.
"#
            ),
        )
        .unwrap();
        // Only the provider changes. The same cached consumer must reject
        // an incompatible width, then run again when the width is restored.
        for (width, values) in [(2, "42, last"), (1, "last"), (2, "42, last")] {
            fs::write(
                &source,
                format!(
                    r#"module {provider}.Row.
pub struct Row {{ values: Array[{width}, Int] }}.
pub (row: Row) first(): Int -> row.values[0].
pub create(last: Int): Row -> Row {{ values: #[{values}] }}.
"#
                ),
            )
            .unwrap();
            let error = run_client(&app, width == 2, provider);
            if width == 1 {
                assert_eq!(error.matches("error[").count(), 1, "{error}");
                for part in [
                    "error[type_mismatch]",
                    "Use.terl:4:",
                    "Array[1, Int]",
                    "Array[2, Int]",
                ] {
                    assert!(error.contains(part), "{error}");
                }
            }
        }
    }
}

#[test]
fn nominal_const_arguments_link_receivers_and_fixed_arrays() {
    let (dir, app) = owner_client_packages();
    fs::write(
        dir.path().join("owner/src/owner/Types.terl"),
        r#"module owner.Types.
pub struct Buffer[const N: Int] { payload: Array[N, Int] }.
pub buffer[const N: Int](payload: Array[N, Int]): Buffer[N] -> Buffer {payload: payload}.
pub (self: Buffer[Size]) read(): Array[Size, Int] -> self.payload.
pub same[const N: Int](a: Buffer[N], b: Buffer[N]): Int -> 42.
pub pair[const N: Int](a: Array[N, Int], b: Array[N, Int]): Array[N, Int] -> b.
"#,
    )
    .unwrap();
    for (body, rejected) in [
        ("same(values, buffer(#[3, 4]))", None),
        (
            "same(values, buffer(#[3]))",
            Some(("buffer(#[3])", "2", "1")),
        ),
        (
            "let result = pair(values.read(), #[42, 43]); result[0]",
            None,
        ),
        (
            "let result = pair(values.read(), #[42]); result[0]",
            Some(("#[42]", "Array[2, Int]", "Array[1, Int]")),
        ),
    ] {
        let line = format!("    {body}.");
        fs::write(
            app.join("src/client/Use.terl"),
            format!("import owner.Types.{{buffer, read, same, pair}}.\nmodule client.Use.\npub answer(): Int ->\n    let values = buffer(#[1, 2]);\n{line}\n"),
        ).unwrap();
        let error = run_client(&app, rejected.is_none(), body);
        if let Some((arg, expected, actual)) = rejected {
            let column = line.find(arg).unwrap() + 1;
            assert_eq!(error.matches("error[").count(), 1, "{body}: {error}");
            assert!(
                error.contains("error[type_mismatch]")
                    && error.contains(&format!("Use.terl:5:{column}")),
                "{body}: {error}"
            );
            assert!(
                error.lines().any(|line| line
                    .split_once("expected:")
                    .is_some_and(|(_, ty)| ty.trim() == expected))
                    && error.lines().any(|line| line
                        .split_once("found:")
                        .is_some_and(|(_, ty)| ty.trim() == actual)),
                "{body}: {error}"
            );
        }
    }
}

#[test]
fn provider_can_transform_a_phantom_role_but_clients_cannot_relabel_it() {
    let (dir, app) = owner_client_packages();
    fs::write(
        dir.path().join("owner/src/owner/Types.terl"),
        r#"module owner.Types.
pub struct First { label: Int }.
pub struct Second { label: Int }.
pub struct Tagged[A, B, T] { payload: T }.
pub tagged[T](value: T): Tagged[First, Second, T] -> Tagged {payload: value}.
pub (self: Tagged[A, B, T]) swapped(): Tagged[B, A, T] -> Tagged {payload: self.payload}.
pub take(t: Tagged[Second, First, Int]): Int -> t.payload.
pub repeat(t: Tagged[Second, Second, Int]): Int -> t.payload.
"#,
    )
    .unwrap();
    for (name, valid) in [("take", true), ("repeat", false)] {
        fs::write(
            app.join("src/client/Use.terl"),
            format!("import owner.Types.{{tagged, swapped, {name}}}.\nmodule client.Use.\npub answer(): Int ->\n    let value = tagged(42).swapped();\n    {name}(value).\n"),
        ).unwrap();
        let error = run_client(&app, valid, name);
        if !valid {
            assert_eq!(error.matches("error[").count(), 1, "{error}");
            for expected in [
                "error[type_mismatch]",
                "Use.terl:5:12",
                "owner.Types.Second",
                "owner.Types.First",
            ] {
                assert!(error.contains(expected), "{error}");
            }
        }
    }
}

#[test]
fn forwarding_concrete_records_retains_the_return_application() {
    let (dir, app) = owner_client_packages();
    fs::write(
        dir.path().join("owner/src/owner/Types.terl"),
        r#"module owner.Types.
pub struct Box[T] { value: T }.
pub boxed(value: Int): Box[Int] -> Box {value: value}.
pub unbox(item: Box[Int]): Int -> item.value.
pub struct Buffer[const N: Int] { payload: Array[N, Int] }.
pub buffer(payload: Array[2, Int]): Buffer[2] -> Buffer {payload: payload}.
pub read(item: Buffer[2]): Array[2, Int] -> item.payload.
"#,
    )
    .unwrap();
    for body in [
        "let item = boxed(42); unbox(item)",
        "let item = buffer(#[42, 43]); let values = read(item); values[0]",
        "let values = read(buffer(#[42, 43])); values[0]",
    ] {
        fs::write(
            app.join("src/client/Use.terl"),
            format!("import owner.Types.{{boxed, unbox, buffer, read}}.\nmodule client.Use.\npub answer(): Int -> {body}.\n"),
        ).unwrap();
        run_client(&app, true, body);
    }
}

#[test]
fn opaque_arguments_survive_provider_calls_until_storage_selection() {
    let (dir, app) = owner_client_packages();
    let provider = r#"module owner.Types.
pub struct First { label: Int }.
pub struct Second { label: Int }.
pub opaque type Tagged[A, B, T] = T.
pub tagged[T](value: T): Tagged[First, Second, T] -> Tagged(value).
pub (self: Tagged[A, B, T]) payload(): T -> self.
pub (self: Tagged[A, B, T]) swapped(): Tagged[B, A, T] -> Tagged(self.payload()).
pub trait Measure[X] { (value: X) measure(): Int. }.
pub impl Measure for Tagged[First, Second, Int] {
    (value: Tagged[First, Second, Int]) measure(): Int -> 0.
}.
pub impl Measure for Tagged[Second, First, Int] {
    (value: Tagged[Second, First, Int]) measure(): Int -> value.payload().
}.
pub measured[X: Measure](value: X): Int -> value.measure().
pub select(t: Tagged[First, Second, Int]): Int -> 0.
pub select(t: Tagged[Second, First, Int]): Int -> t.payload().
pub repeat(t: Tagged[Second, Second, Int]): Int -> t.
"#;
    fs::write(dir.path().join("owner/src/owner/Types.terl"), provider).unwrap();
    for (body, rejection) in [
        (
            "let value = tagged(42); select(value.swapped()) - select(value)",
            None,
        ),
        (
            "let value = tagged(42); measured(value.swapped()) - measured(value)",
            None,
        ),
        (
            "let values = [tagged(tagged(42))]; values[0].payload().payload()",
            None,
        ),
        (
            "repeat(tagged(42).swapped())",
            Some("expected: owner.Types.Second"),
        ),
        ("tagged(42)", Some("expected: Int")),
        (
            "Tagged(42).payload()",
            Some("cannot construct opaque type owner.Types.Tagged"),
        ),
    ] {
        fs::write(
            app.join("src/client/Use.terl"),
            format!(
                r#"import owner.Types.{{Tagged, tagged, swapped, payload, select, repeat, measured}}.
module client.Use.
pub answer(): Int -> {body}.
"#
            ),
        )
        .unwrap();
        let error = run_client(&app, rejection.is_none(), body);
        if let Some(message) = rejection {
            assert!(error.contains(message), "{body}: {error}");
            assert!(!error.contains("native_ir."), "{body}: {error}");
        }
    }
}

#[test]
fn opaque_constructor_checks_explicit_roles_and_phantom_binders() {
    let (dir, app) = owner_client_packages();
    fs::write(
        app.join("src/client/Use.terl"),
        "import owner.Types.{make, take}.\nmodule client.Use.\npub answer(): Int -> take(make[Int](42)).\n",
    ).unwrap();
    for (init, rejection) in [
        ("Token(value)", None),
        ("Token[First, T](value)", None),
        ("Token[Second, T](value)", Some("expected: First")),
        ("Token[T](value)", Some("wrong type-argument arity")),
        ("Token[First, T](value)", None),
    ] {
        fs::write(
            dir.path().join("owner/src/owner/Types.terl"),
            format!(
                r#"module owner.Types.
pub struct First {{ label: Int }}.
pub struct Second {{ label: Int }}.
pub opaque type Token[A, T] = Int.
pub make[T](value: Int): Token[First, T] -> {init}.
pub take(t: Token[First, Int]): Int -> t.
"#
            ),
        )
        .unwrap();
        let error = run_client(&app, rejection.is_none(), init);
        if let Some(message) = rejection {
            assert!(error.contains(message), "{init}: {error}");
        }
    }
}

#[test]
fn opaque_identities_remain_distinct_in_nested_provider_returns() {
    let (dir, app) = owner_client_packages();
    fs::write(
        app.join("src/client/Use.terl"),
        "import owner.Types.{make, take}.\nmodule client.Use.\npub answer(): Int -> take(make()).\n",
    )
    .unwrap();
    for (container, body) in [
        ("List[Token[First]]", "[issue()]"),
        ("{Token[First], Int}", "{issue(), 7}"),
        ("Option[Token[First]]", "Some(issue())"),
    ] {
        for role in ["First", "Second"] {
            fs::write(
                dir.path().join("owner/src/owner/Types.terl"),
                format!(
                    r#"import std.core.Option.{{Option, Some}}.
module owner.Types.
pub struct First {{ label: Int }}.
pub struct Second {{ label: Int }}.
pub opaque type Token[A] = Int.
pub issue(): Token[{role}] -> Token(42).
pub make(): {container} -> {body}.
pub take(t: {container}): Int -> 42.
"#
                ),
            )
            .unwrap();
            let error = run_client(&app, role == "First", container);
            if role == "Second" {
                assert!(
                    error.contains("error[type_mismatch]"),
                    "{container}: {error}"
                );
                assert!(error.contains("Types.terl:7:"), "{container}: {error}");
                assert!(
                    error.contains("First") && error.contains("Second"),
                    "{container}: {error}"
                );
            }
        }
    }
}

#[test]
fn constructors_require_structural_evidence_even_when_unused() {
    let (dir, app) = owner_client_packages();
    let provider = r#"module owner.Types.
pub struct Good { number: Int }.
pub struct Wrong { number: String }.
pub struct Other { id: Int }.
pub good(): Good -> Good { number: 42 }.
pub wrong(): Wrong -> Wrong { number: "bad" }.
pub other(): Other -> Other { id: 1 }.
pub struct Bound[T] { item: T }.
pub constructor Bound[T => {number: Int}] {
    (item: T): Bound[T] -> Bound {item: item}
}.
pub struct Box[T] { item: T, number: Int }.
pub constructor Box[T => {number: Int}] {
    (item: T): Box[T] -> Box {item: item, number: item.number}
}.
pub local(): Int -> let x = Box(good()); x.number.
"#;
    let types = dir.path().join("owner/src/owner/Types.terl");
    fs::write(&types, provider).unwrap();
    let imports = "import owner.Types.{Box, Bound, good, wrong, other, local}.";
    for (body, valid) in [
        ("local()", true),
        ("let x = Box(good()); x.number", true),
        ("let x = Bound(good()); x.item.number", true),
        ("let x = Bound(wrong()); 42", false),
        ("let x = Box(other()); 42", false),
        ("let x = Bound[Int](5); 42", false),
    ] {
        fs::write(
            app.join("src/client/Use.terl"),
            format!("{imports}\nmodule client.Use.\npub answer(): Int -> {body}.\n"),
        )
        .unwrap();
        let error = run_client(&app, valid, body);
        if !valid {
            assert!(error.contains("unproven_implication"), "{body}: {error}");
        }
    }
    fs::write(
        &types,
        format!("{provider}pub invalid(): Bound[Int] -> Bound(5).\n"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(dir.path().join("owner"))
        .args(["check", "src/owner/Types.terl"])
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(error.contains("unproven_implication"), "{error}");
}

#[test]
fn nested_constructor_bounds_survive_import_and_provider_changes() {
    let (dir, app) = owner_client_packages();
    let types = dir.path().join("owner/src/owner/Types.terl");
    let provider = r#"module owner.Types.
pub struct FittingDays { value: Int }.
pub struct TestingDays { value: Int }.
pub struct SwarmPeriod[D] { days: D }.
pub struct Fit { fitted: SwarmPeriod[FittingDays] }.
pub fit(): Fit -> Fit { fitted: SwarmPeriod {days: FittingDays {value: 42}} }.
pub struct ModelBox[Models] { source: Models, observed: Int }.
pub constructor ModelBox[Models => {fitted: SwarmPeriod[FittingDays]}] {
    (models: Models): ModelBox[Models] -> ModelBox {source: models, observed: models.fitted.days.value}
}.
"#;
    fs::write(
        app.join("src/client/Use.terl"),
        "import owner.Types.{ModelBox, fit}.\nmodule client.Use.\npub answer(): Int -> let x = ModelBox(fit()); x.observed.\n",
    )
    .unwrap();
    // Only the requirement changes. Both types have the same physical layout.
    for valid in [true, false, true] {
        let days = if valid { "FittingDays" } else { "TestingDays" };
        let bound = format!("=> {{fitted: SwarmPeriod[{days}]}}");
        fs::write(
            &types,
            provider.replace("=> {fitted: SwarmPeriod[FittingDays]}", &bound),
        )
        .unwrap();
        let error = run_client(&app, valid, days);
        if !valid {
            for detail in [
                "unproven_implication",
                "fitted",
                "FittingDays",
                "TestingDays",
            ] {
                assert!(error.contains(detail), "{error}");
            }
        }
    }
}

#[test]
fn standalone_tests_link_transitive_providers_and_refresh_results() {
    let dir = tempfile::tempdir().unwrap();
    let probe = dir.path().join("probe");
    fs::create_dir(&probe).unwrap();
    fs::write(
        probe.join("Read.terl"),
        r#"import probe.Row.{create, first}.
module probe.Read.
pub answer(): Int ->
    let row = create();
    let values = row.values;
    if { values == #[42, 9] and values[0] == 42 -> row.first(); _ -> 0 }.
"#,
    )
    .unwrap();
    fs::write(
        probe.join("FieldTest.terl"),
        "import probe.Read.{answer}.\nmodule probe.FieldTest.\n@test\npub imported_fields(): Bool -> answer() == 42.\n",
    )
    .unwrap();
    let provide = |number: i32| {
        fs::write(
            probe.join("Row.terl"),
            format!(
                r#"module probe.Row.
pub struct Row {{ values: Array[2, Int] }}.
pub (row: Row) first(): Int -> row.values[0].
pub create(): Row -> Row {{ values: #[{number}, 9] }}.
"#
            ),
        )
        .unwrap();
    };
    let run = |command: &str, path: &str, success: bool| {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args([command, path, "--cache-dir", "cache"])
            .output()
            .unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            output.status.code(),
            Some(i32::from(!success)),
            "{command} {path}: {log}"
        );
        log
    };
    provide(42);
    run("check", "probe/FieldTest.terl", true);
    run("test", "probe/FieldTest.terl", true);
    run("test", "probe", true);
    // Keep every signature and both consumers unchanged. Only the body of
    // the indirect provider changes, so a stale success would hide this failure.
    provide(41);
    let error = run("test", "probe", false);
    assert!(
        error.contains("imported_fields") && error.contains("FAILED"),
        "{error}"
    );
    provide(42);
    run("test", "probe", true);
}

#[test]
fn rejected_trait_calls_point_to_the_invocation_not_the_import() {
    let (dir, app) = owner_client_packages();
    fs::write(
        dir.path().join("owner/src/owner/Types.terl"),
        r#"module owner.Types.
pub trait Measure[T] { (value: T) measure(): Int. }.
pub struct Good { value: Int }.
pub struct Wrong { value: Int }.
pub good(): Good -> Good { value: 42 }.
pub wrong(): Wrong -> Wrong { value: 42 }.
pub impl Measure for Good {
    (value: Good) measure(): Int -> value.value.
}.
pub measured[T: Measure](value: T): Int -> value.measure().
pub identity(value: Int): Int -> value.
"#,
    )
    .unwrap();

    for (import, call) in [("measured", "measured"), ("measured as length", "length")] {
        for (first, second, line) in [("good", "wrong", 5), ("wrong", "good", 4)] {
            let source = format!(
                r#"import owner.Types.{{good, wrong, identity, {import}}}.
module client.Use.
pub answer(): Int ->
    let one = identity({call}({first}()));
    let two = identity({call}({second}()));
    one + two.
"#
            );
            fs::write(app.join("src/client/Use.terl"), &source).unwrap();
            let error = run_client(&app, false, &source);
            let column = source.lines().nth(line - 1).unwrap().find(call).unwrap() + 1;
            assert_eq!(error.matches("error[").count(), 1, "{error}");
            assert!(
                error.contains(&format!("Use.terl:{line}:{column}")),
                "{error}"
            );
            assert!(
                error.contains("owner.Types.Measure[owner.Types.Wrong]"),
                "{error}"
            );
        }
    }
}

#[test]
fn helper_selection_follows_reachable_calls_across_cached_edits() {
    let (dir, app) = owner_client_packages();
    let manifest = dir.path().join("owner/terlan.toml");
    let mut package = fs::read_to_string(&manifest).unwrap();
    package.push_str(
        r#"[native.rust]
crate = "owner_native"
path = "native"
helper = "owner-missing-helper"
helper_env = "TERLAN_OWNER_TEST_HELPER"
"#,
    );
    fs::write(manifest, package).unwrap();
    fs::write(
        dir.path().join("owner/src/owner/Types.terl"),
        "module owner.Types.\npub value(): Int -> 42.\n",
    )
    .unwrap();
    fs::create_dir_all(app.join("tests/client")).unwrap();
    fs::write(
        app.join("tests/client/UseTest.terl"),
        "import client.Use.{answer}.\nmodule client.UseTest.\n@test\npub check_answer(): Bool -> answer() == 42.\n",
    )
    .unwrap();
    // Keep the import and public signatures identical. Only the entry's
    // reachable calls change, including on a warm image cache hit.
    for used in [false, false, true, true, false] {
        let body = if used { "unused()" } else { "42" };
        fs::write(
            app.join("src/client/Use.terl"),
            format!(
                "import owner.Types.\nmodule client.Use.\npub unused(): Int -> Types.value().\npub answer(): Int -> {body}.\n"
            ),
        )
        .unwrap();
        for args in [
            ["run", "Check.terls"],
            ["test", "tests/client/UseTest.terl"],
            ["test", "tests"],
        ] {
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(&app)
                .env_remove("TERLAN_OWNER_TEST_HELPER")
                .args(args)
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                output.status.success(),
                !used,
                "{args:?} used={used}: {err}"
            );
            if used {
                assert!(
                    err.contains("owner-missing-helper") && err.contains("manifest is missing"),
                    "{args:?}: {err}"
                );
            }
        }
    }
}

#[test]
fn opaque_projection_preserves_the_declared_nested_role() {
    let (dir, app) = owner_client_packages();
    fs::write(
        app.join("src/client/Use.terl"),
        "import owner.Types.{make, read}.\nmodule client.Use.\npub answer(): Int -> read(make()).\n",
    )
    .unwrap();
    for role in ["First", "Second", "First"] {
        fs::write(
            dir.path().join("owner/src/owner/Types.terl"),
            format!(
                r#"module owner.Types.
pub struct First {{ label: Int }}.
pub struct Second {{ label: Int }}.
pub opaque type Scale[R] = Int.
pub opaque type Viewport = {{Int, Scale[First]}}.
fields(view: Viewport): {{Int, Scale[{role}]}} -> view.
pub make(): Viewport -> Viewport({{42, Scale[First](1)}}).
pub read(view: Viewport): Int ->
    case fields(view) {{ {{width, _scale}} -> width }}.
"#
            ),
        )
        .unwrap();
        let error = run_client(&app, role == "First", role);
        if role == "Second" {
            assert!(
                error.contains("Types.terl:6:") && error.contains("Viewport"),
                "{error}"
            );
        }
    }
}

#[test]
fn rejected_patterns_locate_the_binding_and_keep_independent_diagnostics() {
    let (dir, app) = owner_client_packages();
    fs::write(
        dir.path().join("owner/src/owner/Types.terl"),
        "import std.core.Option.{Option, Some}.\nmodule owner.Types.\npub pair(): Option[{Int, Int}] -> Some({42, 0}).\n",
    )
    .unwrap();
    let source = r#"import owner.Types.{pair}.
import std.core.Option.{Option, Some, None}.
module client.Use.
pub struct Books { value: Int }.
pub trait Advance[T] { (books: T) advance(): Option[Int]. }.
pub impl Advance for Books {
    (books: Books) advance(): Option[Int] ->
        when {
            Some(signal) <- if {
                books.value > 0 ->
                    when {
                        Some({near, _, _, _}) <- pair()
                    } else { _ -> None };
                    Some(near);
                true -> Some(books.value)
            }
        } else { _ -> None };
        Some(signal).
}.
pub answer(): Int ->
    let books = Books { value: 1 };
    case books.advance() { Some(value) -> value; None -> 0 }.
"#;
    let write = |text: &str| fs::write(app.join("src/client/Use.terl"), text).unwrap();
    let valid = source.replace("{near, _, _, _}", "{near, _}");
    write(&valid);
    run_client(&app, true, &valid);
    write(source);
    let error = run_client(&app, false, source);
    assert_eq!(error.matches("error[").count(), 1, "{error}");
    assert!(
        error.contains("Use.terl:12:25") && error.contains("tuple arity mismatch"),
        "{error}"
    );
    write(&source.replace("Some(near)", "Some(near + unrelated)"));
    let error = run_client(&app, false, source);
    assert!(
        error.contains("tuple arity mismatch") && error.contains("unrelated"),
        "{error}"
    );
    assert!(!error.contains("value `near`"), "{error}");
    write(&valid);
    run_client(&app, true, &valid);
}

#[test]
fn nested_expression_errors_point_to_the_forbidden_operation() {
    let (dir, app) = owner_client_packages();
    fs::write(
        dir.path().join("owner/src/owner/Types.terl"),
        "module owner.Types.\npub struct Reader { #secret: Int }.\npub struct Receipt { value: Int }.\n",
    )
    .unwrap();
    for (body, site, reason) in [
        (
            "Receipt {value: 3}",
            "Receipt {value: 3}",
            "cannot raw-construct imported struct",
        ),
        (
            "Receipt(value = reader.#secret)",
            "reader.#secret",
            "private field secret",
        ),
    ] {
        let source = format!(
            "module client.Use.\nimport owner.Types.{{Reader, Receipt}}.\npub forge(reader: Reader): Receipt ->\n    {body}.\n"
        );
        fs::write(app.join("src/client/Use.terl"), &source).unwrap();
        let start = source.find(site).unwrap();
        for command in ["check", "build"] {
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(&app)
                .args([
                    command,
                    "src/client/Use.terl",
                    "--diagnostic-format",
                    "json",
                ])
                .output()
                .unwrap();
            let log = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
            assert_eq!(output.status.code(), Some(1), "{command}: {log}");
            assert!(log.contains(reason), "{command}: {log}");
            let diagnostic: serde_json::Value =
                serde_json::from_str(&log).unwrap_or_else(|_| panic!("{command}: {log}"));
            assert_eq!(diagnostic["start"], start, "{command}: {log}");
            assert_eq!(diagnostic["end"], start + site.len(), "{command}: {log}");
        }
    }
}

#[test]
fn selected_imports_share_a_name_with_other_local_arities() {
    let (_dir, app) = client_project(&["client"]);
    let script = app.join("Arity.terls");
    let source = r#"import std.core.Int.{to_string}.
import std.core.Unit.

to_string(a: Int, b: Int): Int -> a + b.
combine(f: (Int, Int) -> Int): Int -> f(20, 22).
render(f: (Int) -> String): String -> f(42).

assert(to_string(2, 3) == 5);
assert(to_string(3) == "3");
assert(combine(to_string) == 42);
assert(render(to_string) == "42");
Unit.
"#;
    fs::write(&script, source).unwrap();
    for mode in ["check", "run"] {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(&app)
            .args([mode, "Arity.terls"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let module = app.join("src/client/Use.terl");
    let alias = r#"module client.Use.
import std.core.Int.{to_string as calculate}.

calculate(a: Int, b: Int, c: Int = 2): Int -> a + b + c.
pub answer(): Int ->
    if { calculate(5) == "5" -> calculate(20, 20); _ -> 0 }.
"#;
    fs::write(&module, alias).unwrap();
    run_client(&app, true, "aliased provider and defaulted local call");
    fs::write(
        &module,
        alias.replace("calculate(20, 20)", "calculate(20, false)"),
    )
    .unwrap();
    let error = run_client(&app, false, "local argument mismatch");
    assert!(error.contains("Int") && error.contains("Bool"), "{error}");
    assert!(!error.contains("has no imported function"), "{error}");
}

#[test]
fn defaulted_import_keeps_its_accepted_arities() {
    let (_dir, app) = owner_client_packages();
    fs::write(
        app.join("../owner/src/owner/Math.terl"),
        "module owner.Math.\npub add(n: Int, offset: Int = 2): Int -> n + offset.\n",
    )
    .unwrap();
    fs::write(
        app.join("src/client/Use.terl"),
        r#"module client.Use.
import owner.Math.{add}.

add(a: Int, b: Int, c: Int): Int -> a + b + c.
pub answer(): Int ->
    if { add(40) == 42 and add(39, 3) == 42 -> add(20, 21, 1); _ -> 0 }.
"#,
    )
    .unwrap();
    run_client(&app, true, "one imported declaration accepts two arities");
}

#[test]
fn imported_constructor_sequences_keep_effect_order_across_overloads() {
    let (_dir, app) = owner_client_packages();
    let provider = app.join("../owner/src/owner/Sample.terl");
    fs::write(
        &provider,
        r#"import std.core.Unit.
import std.io.Console.{eprintln}.
module owner.Sample.

pub struct Sample {n: Int}.
finish(label: String): Unit -> eprintln(label).

pub constructor Sample {
    (n: Int): Sample ->
        let next = n + 1;
        finish("first");
        (finish("second"));
        Sample {n: next};
    (a: Int, b: Int): Sample ->
        finish("third");
        Sample {n: a + b}
}.
"#,
    )
    .unwrap();
    fs::write(
        app.join("src/client/Use.terl"),
        r#"module client.Use.
import owner.Sample.{Sample}.
pub answer(): Int ->
    let left = Sample(19);
    let right = Sample(20, 2);
    left.n + right.n.
"#,
    )
    .unwrap();
    for mode in ["original", "--write", "--check"] {
        if mode != "original" {
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(app.join("../owner"))
                .args(["fmt", mode, "src/owner/Sample.terl"])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "fmt {mode}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        if mode != "--write" {
            let log = run_client(&app, true, mode);
            assert_eq!(log.trim(), "first\nsecond\nthird", "{mode}");
        }
    }
}
