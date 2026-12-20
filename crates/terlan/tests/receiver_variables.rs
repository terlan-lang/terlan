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
