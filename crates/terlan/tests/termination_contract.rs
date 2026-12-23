//! Exercise proof propagation through source checking and emitted CoreIR.
use std::{fs, process::Command};

fn compile(mode: &str, body: &str) -> std::process::Output {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("Proof.terl"),
        format!("module probe.Proof.\n{body}"),
    )
    .unwrap();
    Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(dir.path())
        .args([mode, "Proof.terl"])
        .output()
        .unwrap()
}

fn proofs(body: &str) -> std::collections::BTreeMap<String, serde_json::Value> {
    proofs_at_arity(body, 1)
}

fn proofs_at_arity(
    body: &str,
    arity: usize,
) -> std::collections::BTreeMap<String, serde_json::Value> {
    let output = compile("emit-core", body);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let functions = report["core"]["termination"]["functions"]
        .as_array()
        .unwrap();
    functions
        .iter()
        .filter(|f| f["arity"] == arity)
        .map(|f| (f["function"].as_str().unwrap().to_owned(), f.clone()))
        .collect()
}

#[test]
fn totality_requires_every_invoked_callee() {
    let evidence = proofs(
        r#"
pub constructor Number {
    (n: Int): Int -> loop(n)
}.
pub build(n: Int): Int -> Number(n).
pub constructor Value {
    (n: Int, extra: Int = 1): Int -> n + extra
}.
pub create(n: Int): Int -> Value(n).
pub relay(n: Int): Int -> wrapper(n).
pub wrapper(n: Int): Int -> loop(n).
pub loop(n: Int): Int -> loop(n).
pub indirect(f: (Int) -> Int): Int -> f(3).
pub forward(f: (Int) -> Int): (Int) -> Int -> f.
pub guarded(n: Int): Int -> if { n > 0 -> guarded(n - 1); _ -> wrapper(n) }.
pub left(n: Int): Int -> if { n > 0 -> right(n - 1); _ -> 0 }.
pub right(n: Int): Int -> if { n > 0 -> left(n - 1); _ -> relay(n) }.
pub success(n: Int): Int -> n + 1.
pub safe(n: Int): Int -> success(n).
"#,
    );
    for name in ["loop", "relay", "wrapper"] {
        let item = &evidence[name];
        assert_eq!(item["state"], "proven_nonterminating", "{item}");
        assert_eq!(
            item["reason"],
            if name == "loop" {
                "unconditional_cycle"
            } else {
                "nonterminating_callee"
            }
        );
    }
    for name in ["build", "indirect", "guarded", "left", "right"] {
        let item = &evidence[name];
        assert_eq!(item["state"], "unproven", "{item}");
        assert_eq!(item["reason"], "unproven_callee", "{item}");
        assert!(item["measure"].as_array().unwrap().is_empty());
    }
    for name in ["success", "safe", "forward", "create"] {
        assert_eq!(evidence[name]["state"], "proven", "{name}");
    }
}

#[test]
fn constant_admission_checks_unselected_calls_transitively() {
    let source = r#"
const repeat(n: Int): Int -> repeat(n).
const relay(n: Int): Int -> repeat(n).
const choose(n: Int): Int -> case n { 0 -> 42; _ -> relay(n) }.
const ANSWER: Int = choose(0).
pub value(): Int -> ANSWER.
"#;
    let rejected = compile("check", source);
    let diagnostics = String::from_utf8_lossy(&rejected.stderr);
    assert_eq!(rejected.status.code(), Some(1), "{diagnostics}");
    assert!(
        diagnostics.contains("CONST_TOTALITY_UNPROVEN"),
        "{diagnostics}"
    );
    let accepted = compile(
        "check",
        &source.replace("-> repeat(n).\nconst relay", "-> n.\nconst relay"),
    );
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
}

#[test]
fn guarded_descent_requires_a_prior_bound_on_the_same_binding() {
    let evidence = proofs(
        r#"
pub late(n: Int): Bool -> if { late(n - 1) and n > 0 -> true; _ -> false }.
pub early(n: Int): Bool -> if { n > 0 and early(n - 1) -> true; _ -> false }.
pub both(n: Int): Bool -> n > 0 and both(n - 1).
pub either(n: Int): Bool -> 0 >= n or either(n - 1).
pub unsafe_or(n: Int): Bool -> n > 0 or unsafe_or(n - 1).
pub shadow(n: Int): Int -> if { n > 0 -> case 3 { n -> shadow(n - 1) }; _ -> 0 }.
pub nested(n: Int): Int -> if { n > 0 -> case {3, 5} { {n, _} -> nested(n - 1) }; _ -> 0 }.
pub rename(n: Int): Int -> if { n > 0 -> case n { m -> rename(m - 1) }; _ -> 0 }.
pub branch(n: Int): Int -> if { n > 0 -> (let n = 3; branch(n - 1)); _ -> 0 }.
pub let_alias(n: Int): Int -> if { n > 0 -> (let next = n; let_alias(next - 1)); _ -> 0 }.
"#,
    );
    for name in ["late", "unsafe_or", "shadow", "nested", "branch"] {
        let item = &evidence[name];
        assert_eq!(item["state"], "unproven", "{item}");
        assert_eq!(
            item["recursive_calls"][0]["argument_relations"][0], "unknown",
            "{item}"
        );
    }
    for name in ["early", "both", "either", "rename", "let_alias"] {
        let item = &evidence[name];
        assert_eq!(item["state"], "proven", "{item}");
        assert_eq!(item["reason"], "guarded_integer_descent", "{item}");
    }
}

#[test]
fn short_circuit_const_calls_check_types_without_running_skipped_operands() {
    let source = r#"
const countdown(n: Int): Bool -> n <= 0 or countdown(n - 1).
const positive(n: Int): Bool -> n > 0.
const positive(n: Int, x: Int): Bool -> n > x.
const X: Bool = false and positive(1).
const Y: Bool = true or positive(1, 2).
const A: Bool = false and (1 rem 0 == 0).
const B: Bool = true or (1 rem 0 == 0).
const C: Bool = countdown(3).
pub answer(): Bool -> (A or B) and C and (X or Y).
"#;
    let accepted = compile("check", source);
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    for (expr, error) in [
        ("false and 3", "CONST_TYPE_MISMATCH"),
        ("true or missing()", "CONST_TYPE_MISMATCH"),
        ("true and (1 rem 0 == 0)", "CONST_DIVISION_BY_ZERO"),
        ("false or (1 rem 0 == 0)", "CONST_DIVISION_BY_ZERO"),
    ] {
        let rejected = compile(
            "check",
            &format!("const BAD: Bool = {expr}.\npub answer(): Bool -> BAD.\n"),
        );
        let err = String::from_utf8_lossy(&rejected.stderr);
        assert_eq!(rejected.status.code(), Some(1), "{expr}: {err}");
        assert!(err.contains(error), "{expr}: {err}");
    }
}

#[test]
fn imported_const_calls_retain_the_declaring_module_and_its_proof() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src/probe");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        dir.path().join("terlan.toml"),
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
    fs::write(
        src.join("Use.terl"),
        r#"module probe.Use.
import probe.Provider.{choose as select}.
const helper(n: Int): Int -> 99.
const relay(n: Int): Int -> select(n).
const ANSWER: Int = relay(0).
pub value(): Int -> ANSWER.
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("Check.terls"),
        "import probe.Use.{value}. import std.core.Unit. assert(value() == 42); Unit.",
    )
    .unwrap();
    for (helper, accepted) in [("helper(n)", false), ("n + 42", true)] {
        fs::write(
            src.join("Provider.terl"),
            format!(
                r#"module probe.Provider.
pub type Units = Int.
pub const helper(n: Units): Int -> {helper}.
pub const choose(n: Units): Int -> case n {{ 0 -> helper(n); _ -> helper(n) }}.
"#
            ),
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["run", "Check.terls", "--cache-dir", "cache"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&result.stderr);
        if accepted {
            assert!(result.status.success(), "{err}");
        } else {
            assert_eq!(result.status.code(), Some(1), "{err}");
            assert!(err.contains("CONST_TOTALITY_UNPROVEN"), "{err}");
        }
    }
    for (argument, valid) in [("0", true), (r#""wrong""#, false)] {
        fs::write(
            src.join("Use.terl"),
            format!(
                r#"module probe.Use.
import probe.Provider.{{choose}}.
type Units = String.
const ANSWER: Int = choose({argument}).
pub value(): Int -> ANSWER.
"#
            ),
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .args(["run", "Check.terls", "--cache-dir", "cache"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&result.stderr);
        if valid {
            assert!(result.status.success(), "{err}");
        } else {
            assert_eq!(result.status.code(), Some(1), "{err}");
            assert!(err.contains("CONST_TYPE_MISMATCH"), "{err}");
        }
    }
}

#[test]
fn integer_descent_requires_an_integer_domain() {
    let evidence = proofs(
        r#"
pub integral(n: Int): Int -> if { n > 0 -> integral(n - 1); _ -> n }.
pub floating(n: Float): Float -> if { n > 0 -> floating(n - 1); _ -> n }.
pub numeric(n: Number): Number -> if { n > 0 -> numeric(n - 1); _ -> n }.
pub alias(n: Float): Float -> let m = n; if { m > 0 -> alias(m - 1); _ -> n }.
pub left(n: Float): Float -> if { n > 0 -> right(n - 1); _ -> n }.
pub right(n: Float): Float -> if { n > 0 -> left(n - 1); _ -> n }.
"#,
    );
    assert_eq!(evidence["integral"]["reason"], "guarded_integer_descent");
    for name in ["floating", "numeric", "alias", "left", "right"] {
        let item = &evidence[name];
        assert_eq!(item["state"], "unproven", "{item}");
        for edge in item["recursive_calls"].as_array().unwrap() {
            assert_eq!(edge["argument_relations"][0], "unknown", "{edge}");
        }
    }
}

#[test]
fn only_unconditional_forwarding_establishes_a_loop() {
    let evidence = proofs(
        r#"
pub left(x: Int): Int -> right(x).
pub right(x: Int): Int -> left(x).
pub enter(x: Int): Int -> right(x).
pub choose(x: Int): Int -> if { x == 0 -> 1; _ -> left(x) }.
pub possible(x: Int): Int -> if { x == 0 -> 1; _ -> possible(x) }.
pub computed(x: Int): Int -> left(x - 1).
pub indirect(f: (Int) -> Int): Int -> f(0).
"#,
    );
    for name in ["left", "right", "enter"] {
        let item = &evidence[name];
        assert_eq!(item["state"], "proven_nonterminating", "{item}");
        assert!(item["measure"].as_array().unwrap().is_empty());
    }
    for name in ["choose", "possible", "computed", "indirect"] {
        assert_eq!(evidence[name]["state"], "unproven", "{name}");
    }
    let spin = proofs_at_arity("pub spin(): Int -> spin().", 0);
    assert_eq!(spin["spin"]["state"], "proven_nonterminating");
}

#[test]
fn lexicographic_descent_discards_irrelevant_parameters_at_any_arity() {
    let evidence = proofs_at_arity(
        r#"
pub walk(noise: Int, x: Int, y: Int, a: Int, b: Int, c: Int, d: Int, e: Int): Int ->
    if {
        x > 0 -> walk(2, x - 1, 4, a, b, c, d, e);
        y > 0 -> walk(3, x, y - 1, a, b, c, d, e);
        _ -> 0
    }.
pub reset(noise: Int, x: Int, y: Int, a: Int, b: Int, c: Int, d: Int, e: Int): Int ->
    if {
        x > 0 -> reset(2, x - 1, 4, a, b, c, d, e);
        y > 0 -> reset(3, 1, y - 1, a, b, c, d, e);
        _ -> 0
    }.
"#,
        8,
    );
    assert_eq!(evidence["walk"]["reason"], "lexicographic_descent");
    assert_eq!(evidence["walk"]["measure"], serde_json::json!([1, 2]));
    assert_eq!(evidence["reset"]["state"], "unproven");
}

#[test]
fn integer_measures_follow_scoped_transparent_aliases() {
    let evidence = proofs(
        r#"
pub type Counter = Steps.
pub type Steps = Int.
pub type Scalar[T] = T.
pub type Numeric = Float.
pub type First[A, B] = Scalar[A].
pub local(n: Counter): Counter -> if { n > 0 -> local(n - 1); _ -> n }.
pub qualified(n: probe.Proof.Counter): probe.Proof.Counter ->
    if { n > 0 -> qualified(n - 1); _ -> n }.
pub nested(n: Scalar[Scalar[Int]]): Int -> if { n > 0 -> nested(n - 1); _ -> n }.
pub choose(n: First[Int, Float]): Int -> if { n > 0 -> choose(n - 1); _ -> n }.
pub floating(n: First[Numeric, Int]): Float -> if { n > 0 -> floating(n - 1); _ -> n }.
pub numeric(n: Scalar[Number]): Number -> if { n > 0 -> numeric(n - 1); _ -> n }.
pub left(n: Steps): Int -> if { n > 0 -> right(n - 1); _ -> n }.
pub right(n: Int): Int -> if { n > 0 -> left(n - 1); _ -> n }.
"#,
    );
    for name in ["local", "qualified", "nested", "choose", "left", "right"] {
        let item = &evidence[name];
        assert_eq!(item["state"], "proven", "{item}");
        assert_eq!(item["measure"], serde_json::json!([0]));
    }
    for name in ["floating", "numeric"] {
        assert_eq!(evidence[name]["state"], "unproven", "{name}");
    }
}

#[test]
fn const_calls_require_checked_inputs_and_all_branch_results() {
    for source in [
        r#"const ignore(x: Int): Int -> 42. const X: Int = ignore("bad")."#,
        r#"const ignore(x: Int): Bool -> true. const X: Bool = false or ignore("bad")."#,
        r#"const ignore(x: Int): Bool -> true. const X: Bool = true or ignore("bad")."#,
        r#"const ignore(x: List[Int]): Int -> 42. const X: Int = ignore(["bad"])."#,
        r#"const ignore(x: Int): Int -> 42. const X: Int = case 0 { 0 -> 1; _ -> ignore("bad") }."#,
        r#"const branch(x: Int): Int -> case x { 0 -> 42; _ -> "bad" }. const X: Int = branch(0)."#,
        r#"const unused(x: Int): Int -> "bad"."#,
        r#"const X: Int = case 0 { 0 -> 42; _ -> "bad" }."#,
        r#"const X: {Int, List[Int]} = {42, ["bad"]}."#,
        r#"const X: Array[2, Int] = #[1, 2, 3]."#,
        r#"pub struct Row { number: Int }. const X: Row = Row {number: "bad"}."#,
    ] {
        let result = compile("check", &format!("{source}\npub value(): Int -> 1."));
        let diagnostics = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(1), "{source}: {diagnostics}");
        assert!(
            diagnostics.contains("CONST_TYPE_MISMATCH"),
            "{source}: {diagnostics}"
        );
    }
    let source = r#"
type Limit = Int.
const good(n: Limit): Bool -> n <= 0 or good(n - 1).
const keep(items: List[Int]): Bool -> good(3).
const X: Bool = keep([1, 2]).
const Y: {Int, List[Int]} = {42, [1, 2]}.
const Z: Array[2, Int] = #[1, 2].
pub value(): Bool -> X.
"#;
    let result = compile("check", source);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn const_signature_collisions_never_select_the_last_body() {
    for (first, second) in [("Int", "String"), ("String", "Int"), ("Int", "Int")] {
        let source = format!(
            "const pick(x: {first}): Int -> 1.\nconst pick(x: {second}): Int -> 2.\nconst X: Int = pick(1).\npub value(): Int -> X."
        );
        let result = compile("check", &source);
        let diagnostics = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(1), "{diagnostics}");
        assert!(
            diagnostics.contains("AMBIGUOUS_CONST_FUNCTION"),
            "{diagnostics}"
        );
    }
}
