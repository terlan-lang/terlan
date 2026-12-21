//! Exercise the complete native frontend in a subprocess so a worker
//! stack overflow is distinguishable from a source diagnostic.

use std::{fs, process::Command};

#[test]
fn generic_provider_closure_rejects_recursive_arrays_without_aborting() {
    let root = tempfile::tempdir().unwrap();
    let write = |path: &str, body: &str| {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    };
    write(
        "contracts/terlan.toml",
        r#"[package]
name = "contracts"
namespace = "contract"
version = "0.0.0"
[build]
source_roots = ["src"]
artifact = "library"
"#,
    );
    write(
        "client/terlan.toml",
        r#"[package]
name = "client"
version = "0.0.0"
namespace = "client"
[build]
source_roots = ["src"]
artifact = "library"
[dependencies]
contracts = { path = "../contracts" }
"#,
    );
    write(
        "contracts/src/contract/Advance.terl",
        r#"module contract.Advance.
import std.core.Result.{Result}.
pub struct Change[S, O] { current: S, output: O }.
pub trait Advance[M, S, I, O, E] {
    (model: M) advance(state: S, input: I): Result[Change[S, O], E].
}.
"#,
    );
    write(
        "client/src/client/Counter.terl",
        r#"module client.Counter.
import std.core.Result.{Ok, Result}.
import contract.Advance.{Advance, Change}.
pub struct Counter[T] { label: T }.
pub struct State[T] { prior: T, total: Int }.
pub impl Advance[State[T], Int, T, String] for Counter[T] {
    (model: Counter[T]) advance(state: State[T], input: Int): Result[Change[State[T], T], String] ->
        Ok(Change(current = State {prior: model.label, total: state.total + input}, output = state.prior)).
}.
"#,
    );
    write(
        "client/tests/client/CounterTest.terl",
        r#"module client.CounterTest.
import contract.Advance.{Advance, Change}.
import client.Counter.{Counter, State}.
import std.core.Result.{Ok, Err, Result}.
forward[M: Advance[S, I, O, E], S, I, O, E](model: M, state: S, input: I): Result[Change[S, O], E] ->
    model.advance(state, input).
@test
pub applied_provider_dispatches_through_bounds(): Bool ->
    case forward(Counter(label = "new"), State(prior = "old", total = 40), 2) {
        Ok(change) -> change.current.total == 42 and change.output == "old" and change.current.prior == "new";
        Err(_) -> false
    }.
"#,
    );
    // Give each frontend worker independent providers with matching method
    // names and different generic owners, including unimported providers.
    for i in 1..=16 {
        write(
            &format!("contracts/src/contract/Peer{i}.terl"),
            &format!(
                r#"module contract.Peer{i}.
import std.core.Result.{{Ok, Result}}.
import contract.Advance.{{Advance, Change}}.
pub struct Peer{i}[T] {{ item: T }}.
pub impl Advance[T, Int, T, String] for Peer{i}[T] {{
    (model: Peer{i}[T]) advance(state: T, input: Int): Result[Change[T, T], String] ->
        Ok(Change(current = state, output = model.item)).
}}.
"#
            ),
        );
    }
    let unused = "contracts/src/contract/Unreferenced.terl";
    write(
        unused,
        "module contract.Unreferenced. pub answer(): Int -> 42.",
    );
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root.path().join("client"))
            .env_remove("RUST_MIN_STACK")
            .env("TERLAN_BUILD_JOBS", "4")
            .args(["test", "tests", "--coverage", "--coverage-threshold", "100"])
            .output()
            .unwrap()
    };
    let good = run();
    assert!(good.status.success(), "{good:?}");
    assert!(
        String::from_utf8_lossy(&good.stdout)
            .contains("applied_provider_dispatches_through_bounds ... ok"),
        "{good:?}"
    );

    // A warm directory run must also reject a body-only change to a
    // dependency that no test imports. Its public interface is unchanged.
    write(
        unused,
        r#"module contract.Unreferenced. pub answer(): Int -> "wrong"."#,
    );
    let invalid = run();
    let report = String::from_utf8_lossy(&invalid.stderr);
    assert_eq!(invalid.status.code(), Some(1), "{report}");
    assert!(
        report.contains("Unreferenced.terl") && report.contains("type mismatch"),
        "{report}"
    );
    write(
        unused,
        "module contract.Unreferenced. pub answer(): Int -> 42.",
    );

    // Full coverage must still check a new dependency module even though
    // the test and its direct imports have not changed.
    write(
        "contracts/src/contract/Rejected.terl",
        r#"module contract.Rejected.
choose[A](left: A, right: A): A -> left.
pub recursive[T](x: T): T -> choose(x, #[x]).
"#,
    );
    let rejected = run();
    let report = String::from_utf8_lossy(&rejected.stderr);
    assert_eq!(rejected.status.code(), Some(1), "{report}");
    assert!(
        report.contains("Rejected.terl") && report.contains("recursive type"),
        "{report}"
    );
}
