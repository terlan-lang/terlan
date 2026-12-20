//! Generic state, observation error and handler error stay independent through
//! source checking, the imported function call and native trait dispatch.

use std::{fs, process::Command};

#[test]
fn receiver_result_variable_survives_an_imported_state_only_call() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = |path: &str, body: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    };
    write(
        "terlan.toml",
        r#"[package]
name = "probe"
namespace = "probe"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "library"
"#,
    );
    write(
        "src/probe/Provider.terl",
        r#"module probe.Provider.
import std.core.Result.{Result, Ok, Err}.

pub struct Frame[Data] { item: Data }.
pub constructor Frame[Data] { (item: Data): Frame[Data] -> Frame { item: item } }.
pub (value: Frame[Data]) current(): Data -> value.item.

pub trait Handler[Owner, Input, Failure] {
    (owner: Owner) handle(value: Input): Result[Input, Failure].
}.
pub trait Clock[Input] {
    (value: Input) tick(): Input.
}.

pub observe[X](frame: Frame[X], count: Int): Result[Frame[X], String] ->
    Ok(frame).

pub finish[O: Handler[I, E], I, E](owner: O, frame: Frame[I]): Result[I, E] ->
    owner.handle(frame.current()).
"#,
    );
    write(
        "tests/probe/RunnerTest.terl",
        r#"module probe.RunnerTest.
import std.core.Result.{Result, Ok, Err}.
import probe.Provider.{Frame, Handler, Clock}.
import probe.Runner.{Runner}.

pub struct Sample { amount: Int }.
pub struct Worker { accepted: Bool }.

pub impl Clock for Sample {
    (value: Sample) tick(): Sample -> Sample { amount: value.amount + 1 }.
}.

pub impl Handler[Sample, Bool] for Worker {
    (owner: Worker) handle(value: Sample): Result[Sample, Bool] ->
        if {
            owner.accepted -> Ok(value.tick());
            _ -> Err(false)
        }.
}.

@test
pub independent_state_and_failure(): Bool ->
    let runner = Runner(1);
    let frame = Frame(Sample { amount: 41 });
    let accepted = Worker { accepted: true };
    let rejected = Worker { accepted: false };
    runner.run(accepted, frame) == Ok(Sample { amount: 42 })
        and runner.run(rejected, frame) == Err(false).
"#,
    );
    let runner = r#"module probe.Runner.
import std.core.Result.{Result, Ok, Err}.
import probe.Provider.{Frame, Handler, Clock, observe, finish}.

pub struct Runner { count: Int }.
pub constructor Runner { (count: Int): Runner -> Runner { count: count } }.
pub (runner: Runner) run[Strategy: Handler[State, Failure], State: Clock, Failure](
    strategy: Strategy, closing: Frame[State],
): Result[State, Failure] ->
    let count = runner.count;
    case observe(closing, count) {
        Err(reason) -> Ok(closing.current());
        Ok(marked) -> finish(strategy, marked)
    }.
"#;
    let run = |command: &str, path: &str, valid: bool| {
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args([command, path, "--cache-dir", "cache"])
            .output()
            .unwrap();
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if valid {
            assert!(output.status.success(), "{command}: {report}");
            if command == "test" {
                assert!(
                    report.contains("test independent_state_and_failure ... ok"),
                    "{report}"
                );
            }
        } else {
            assert_eq!(output.status.code(), Some(1), "{report}");
            assert!(
                report.contains("generic parameters `State` and `Failure` must remain independent"),
                "{report}"
            );
        }
    };
    let path = "src/probe/Runner.terl";
    write(path, runner);
    run("check", path, true);
    run("test", "tests/probe/RunnerTest.terl", true);

    // An unrelated declaration used to hide the collision by raising the
    // module's highest variable ID. Both layouts must have the same verdict.
    let extended = format!("{runner}\npub third[A, B, C](a: A, b: B, c: C): C -> c.\n");
    write(path, &extended);
    run("check", path, true);
    for source in [runner, extended.as_str()] {
        write(
            path,
            &source.replace("Ok(closing.current())", "Err(closing.current())"),
        );
        run("check", path, false);
    }
}

// A value can carry the enclosing function's type variables without exposing
// those variables as type arguments to its caller.
#[test]
fn explicit_arguments_need_a_generic_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests/probe")).unwrap();
    fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"probe\"\nnamespace = \"probe\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\nartifact = \"library\"\n",
    )
    .unwrap();
    let file = "tests/probe/ArgumentTest.terl";
    let source = r#"module probe.ArgumentTest.
struct Holder {next: (Int) -> Int}.
increment(number: Int): Int -> number + 1.
apply[T](value: T, f: (T) -> T): T -> f(value).
width(value: Dynamic): Int ->
    case value {
        text where is_type(text, String) -> text.length();
        _ -> 0
    }.
@test
pub keep_refined_parameters(): Bool ->
    let holder = Holder {next: increment};
    let label = "terlan";
    let x = 42;
    width(label) == 6 and width(x) == 0
        and label.contains("erl")
        and x.to_string() == "42"
        and apply[Int](41, increment) == 42
        and holder.next(41) == 42.
"#;
    let run = |command: &str, program: &str, expected: Option<&str>| {
        fs::write(root.join(file), program).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args([command, file, "--cache-dir", "cache"])
            .output()
            .unwrap();
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if let Some(message) = expected {
            assert_eq!(output.status.code(), Some(1), "{program}\n{report}");
            assert!(report.contains(message), "{program}\n{report}");
            assert!(!report.contains("native_ir."), "{report}");
        } else {
            assert!(output.status.success(), "{report}");
            assert!(
                report.contains("test keep_refined_parameters ... ok"),
                "{report}"
            );
        }
    };
    run("test", source, None);
    for (before, after) in [
        ("x.to_string()", "x.to_string[Bool]()"),
        ("label.contains(", "label.contains[Int]("),
        ("text.length()", "text.length[String]()"),
        ("is_type(", "is_type[Bool]("),
        ("x.to_string()", "String[Bool](x)"),
        ("width(x) == 0", "Int[Bool](label) == Int(label)"),
        ("f(value)", "f[T](value)"),
        ("holder.next(41)", "holder.next[Int](41)"),
    ] {
        run(
            "check",
            &source.replace(before, after),
            Some("wrong type-argument arity"),
        );
    }
    run(
        "check",
        &source.replace("f(value)", "f(bogus = value)"),
        Some("function values do not accept named arguments"),
    );
    run(
        "test",
        &source.replace("_ -> 0", "_ -> value.length()"),
        Some("found Dynamic"),
    );
    let custom = source.replace(
        "increment(number:",
        "(holder: Holder) count(): Int -> 1.\nincrement(number:",
    );
    run(
        "check",
        &custom.replace("_ -> 0", "_ -> value.count()"),
        Some("cannot select receiver method `count`"),
    );
    run("test", source, None);
}

#[test]
fn explicit_dynamic_trait_keeps_its_owner_across_distinct_native_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = root.join("src/probe");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        root.join("terlan.toml"),
        r#"[package]
name = "probe"
namespace = "probe"
version = "0.1.0"
[build]
source_roots = ["src"]
artifact = "library"
"#,
    )
    .unwrap();
    let provider = r#"module probe.Describe.
pub trait Describe[T] {
    (value: T) describe(): Int.
}.
pub impl Describe for Dynamic {
    (value: Dynamic) describe(): Int ->
        case value {
            text where is_type(text, String) -> text.length();
            _ -> 42
        }.
}.
"#;
    let client = r#"module probe.DescribeTest.
import probe.Describe.
render(input: Dynamic): Int -> input.describe().
@test
pub keep_declared_owner(): Bool ->
    render(1) == 42 and render("terlan") == 6.
"#;
    fs::write(src.join("DescribeTest.terl"), client).unwrap();
    let run = |source: &str, expected: i32| {
        fs::write(src.join("Describe.terl"), source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args([
                "test",
                "src/probe/DescribeTest.terl",
                "--cache-dir",
                "cache",
            ])
            .output()
            .unwrap();
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.code(), Some(expected), "{report}");
        if expected == 0 {
            assert!(
                report.contains("test keep_declared_owner ... ok"),
                "{report}"
            );
        } else {
            assert!(
                report.contains("no impl for trait method") && !report.contains("native_ir."),
                "{report}"
            );
        }
    };
    run(provider, 0);
    run(&provider.replace("Dynamic", "String"), 1);
    run(provider, 0);
}

#[test]
fn renamed_receiver_variables_have_the_same_checked_and_lowered_contract() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fold.terl");
    let source = r#"module fold.
pub struct Bag[V] { item: V }.
pub trait Reduce[C[_]] {
    (values: C[Item]) reduce[Acc](f: (Item) -> Acc): Acc.
}.
pub impl Reduce for Bag {
    (values: Bag[Element]) reduce[Output](f: (Element) -> Output): Output ->
        f(values.item).
}.
"#;
    let contract = |text: &str| {
        fs::write(&file, text).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["emit-core", "fold.terl", "--cache-dir", "cache"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let method = report["core"]["functions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["trait_method"]["method"] == "reduce")
            .unwrap();
        let requirement = report["requirement_observations"]["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "reduce")
            .unwrap();
        let names = requirement["type_variables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|variable| variable["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names, ["Element", "Output"]);
        assert_eq!(method["generic_params"], serde_json::json!(names));
        serde_json::json!([
            report["interface_source"],
            method["trait_method"],
            method["params"],
            requirement["parameter_types"],
            requirement["return_type"],
            requirement["bounds"]
        ])
    };
    let written = source.replace("reduce[Output]", "reduce[Element, Output]");
    assert_eq!(contract(&written), contract(source));
}

#[test]
fn imported_receiver_purity_stays_with_its_overload() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src/provider");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        dir.path().join("terlan.toml"),
        r#"[package]
name = "provider"
namespace = "provider"
version = "0.0.1"
[build]
source_roots = ["src"]
artifact = "library"
"#,
    )
    .unwrap();
    for (imports, method) in [
        (
            "",
            "@compiler.native\npub (item: Effectful) inspect(): Int.",
        ),
        (
            "import std.time.Clock.",
            "pub (item: Effectful) inspect(): Int -> Clock.unix_time_ns().",
        ),
    ] {
        fs::write(
            src.join("Items.terl"),
            format!(
                r#"module provider.Items.
{imports}
pub struct Clean {{ value: Int }}.
pub struct Effectful {{ value: Int }}.
@pure
pub (item: Clean) inspect(): Int -> item.value.
{method}
"#
            ),
        )
        .unwrap();
        for owner in ["Clean", "Effectful", "Clean"] {
            fs::write(
                src.join("Read.terl"),
                format!(
                    r#"module provider.Read.
import provider.Items.
import provider.Items.{{Clean, Effectful}}.
import std.collections.List.
@pure
pub read(items: List[{owner}]): Int ->
    case items {{
        [] -> 0;
        [item | _] -> item.inspect()
    }}.
"#
                ),
            )
            .unwrap();
            let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
                .current_dir(dir.path())
                .args(["--cache-dir", "cache", "check", "src"])
                .output()
                .unwrap();
            let diagnostics = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                output.status.success(),
                owner == "Clean",
                "{method}: {diagnostics}"
            );
            if owner == "Effectful" {
                assert!(
                    diagnostics.contains("effectful imported receiver method call"),
                    "{method}: {diagnostics}"
                );
            }
        }
    }
}
