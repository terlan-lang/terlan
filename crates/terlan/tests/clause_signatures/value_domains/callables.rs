//! Exercise callback and projection results through the package boundary.
use super::{run_domains, run_with_modules};

const RELAY: &str = "relay[T](value: T, f: (T) -> T): T -> f(value).\n";
const FACTORY: &str = "keep[T](v: T): (T) -> T -> (_unused: T) -> v.\n";

fn check(modules: &[(&str, &str)], declarations: &str, bindings: &str) {
    run_with_modules(modules, declarations, |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    {bindings};
    Domains.scalar{i}(answer) and answer == selected"#
        )
    });
}

#[test]
fn branch_factories_preserve_value_domains() {
    check(
        &[],
        &format!("{RELAY}{FACTORY}"),
        "let answer = relay(a, if {flag -> keep(a); _ -> keep(b)})",
    );
}

#[test]
fn matched_factories_preserve_value_domains() {
    let source = format!(
        r#"import std.core.Option.{{Option, None, Some}}.
{RELAY}{FACTORY}choose[T](v: Option[T], other: T): (T) -> T ->
    case v {{Some(item) -> keep(item); None -> keep(other)}}.
"#
    );
    check(
        &[],
        &source,
        "let answer = relay(a, choose(if {flag -> Some(a); _ -> None}, b))",
    );
}

#[test]
fn repeated_callbacks_preserve_value_domains() {
    let source = format!("{FACTORY}twice[T](value: T, f: (T) -> T): T -> f(f(value)).\n");
    check(&[], &source, "let answer = twice(a, keep(selected))");
}

#[test]
fn lexical_callbacks_preserve_value_domains() {
    let source = format!("{RELAY}invoke[T](v: T, relay: (T) -> T): T -> relay(v).\n");
    check(
        &[],
        &source,
        r#"let first = relay(a, (v) -> v);
    let relay = ((v) -> if {flag -> v; _ -> b});
    let answer = invoke(first, relay)"#,
    );
}

#[test]
fn aliased_callbacks_shadow_generics_in_each_domain() {
    check(
        &[],
        r#"choose[T](v: T): T -> v.
invoke[T](v: T, f: (T) -> T): T -> f(v).
"#,
        r#"let first = choose(a);
    let choose = ((v) -> if {flag -> v; _ -> b});
    let alias = choose;
    let answer = invoke(first, alias)"#,
    );
}

#[test]
fn list_callback_results_preserve_value_domains() {
    run_domains(RELAY, |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    let values = [relay(a, (x) -> if {{flag -> x; _ -> b}}), relay(b, (x) -> x)];
    Domains.items{i}(values) and values == [selected, b]"#
        )
    });
}

#[test]
fn comprehension_callback_results_preserve_value_domains() {
    run_domains(RELAY, |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    let values = [{{relay(v, (x) -> if {{flag -> x; _ -> b}}), v}} | v <- [a, b]];
    case values {{
        [{{first, _}} | _] -> Domains.scalar{i}(first) and values == [{{selected, a}}, {{b, b}}];
        _ -> false
    }}"#
        )
    });
}

const OBSERVATION: (&str, &str) = (
    "Observation",
    r#"module provider.Observation.
pub struct Observation[T] { payload: T }.
pub constructor Observation[T] { (value: T): Observation[T] -> Observation {payload: value} }.
pub (value: Observation[T]) extract(): T -> value.payload.
"#,
);

const STATE: (&str, &str) = (
    "State",
    r#"module provider.State.
import provider.Observation.
pub struct State[S, T] { existing: S, current: Observation[T] }.
pub constructor State[S, T] {
    (existing: S, current: Observation[T]): State[S, T] -> State {existing: existing, current: current}
}.
pub (state: State[S, T]) observed(): Observation[T] -> state.current.
"#,
);

const BATCH: (&str, &str) = (
    "Batch",
    r#"module provider.Batch.
import provider.State.
import provider.Observation.
pub struct Batch[S, T] { state: State[S, T] }.
pub constructor Batch[S, T] {
    (state: State[S, T]): Batch[S, T] -> Batch {state: state}
}.
pub (batch: Batch[S, T]) latest(): T -> batch.state.observed().extract().
"#,
);

#[test]
fn nested_record_receivers_preserve_value_domains() {
    check(
        &[OBSERVATION, STATE, BATCH],
        "import provider.Observation.\nimport provider.State.\nimport provider.Batch.\n",
        "let batch = Batch(State(flag, Observation(selected))); let answer = batch.latest()",
    );
}

const READ: &str =
    "import provider.Observation.\nread[T](value: Observation[T]): T -> value.payload.\n";

#[test]
fn private_record_projections_preserve_value_domains() {
    check(
        &[OBSERVATION],
        READ,
        "let obs = Observation(selected); let answer = read(obs)",
    );
}

#[test]
fn recursive_record_projections_preserve_value_domains() {
    check(
        &[OBSERVATION],
        r#"import provider.Observation.
read[T](value: Observation[T], more: Bool): T ->
    if {more -> read(value, false); _ -> value.payload}.
"#,
        "let answer = read(Observation(selected), true)",
    );
}

#[test]
fn returned_record_projections_preserve_value_domains() {
    let source = format!("{READ}access[T](_example: T): (Observation[T]) -> T -> read.\n");
    check(
        &[OBSERVATION],
        &source,
        "let call = access(selected); let answer = call(Observation(selected))",
    );
}

#[test]
fn nested_recursive_forwarding_keeps_distinct_callback_captures() {
    run_domains(
        r#"advance[T](n: Int, item: T, f: (T) -> T): T ->
    if {n == 0 -> item; _ -> advance(n - 1, f(item), f)}.
walk[T](n: Int, item: T, f: (T) -> T): T ->
    if {n == 0 -> item; _ -> walk(n - 1, advance(2, item, f), f)}.
"#,
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let other = if {{flag -> b; _ -> a}};
    let left = walk(2, other, (v) -> selected);
    let right = walk(2, left, (v) -> other);
    Domains.scalar{i}(left) and Domains.scalar{i}(right)
        and left == selected and right == other"#
            )
        },
    );
}

fn capture_endpoints(construction: &str) {
    let source = format!(
        r#"struct Endpoint[T] {{ handle: () -> T }}.
endpoint[T](read: () -> T): Endpoint[T] -> {construction}.
"#
    );
    run_domains(&source, |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    let first = endpoint(() -> selected);
    let second = endpoint(() -> b);
    let read = first.handle;
    let other = second.handle;
    let result = read();
    Domains.scalar{i}(result) and result == selected and other() == b and read() == selected"#
        )
    });
}

#[test]
fn returned_record_literals_keep_nullary_callbacks() {
    capture_endpoints("Endpoint {handle: (() -> read())}");
}

#[test]
fn returned_record_constructors_keep_nullary_callbacks() {
    capture_endpoints("Endpoint(handle = () -> read())");
}

#[test]
fn explicit_open_lambdas_keep_widened_operands() {
    super::run_domains("", |_| {
        r#"let first = if {flag -> a; _ -> b};
    let second = if {flag -> b; _ -> a};
    let term = ((value: Term) -> value == first);
    let dynamic = ((value: Dynamic, accept) -> accept and value == second);
    term(first) and dynamic(second, true) and not dynamic(second, false)
        and term(second) == (first == second) and dynamic(first, true) == (first == second)"#
            .into()
    });
}

/// Changing a sibling must allow the suspended closures to be restored.
/// Changing their factory must invalidate those same closures, including
/// domains where both inputs have the same representation and value.
#[test]
fn suspending_factory_edits_preserve_and_invalidate_each_capture() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.Unit.
import std.io.Console.{println}.
import std.vm.Process.
pause[T](value: T): T ->
    let _parked = Process.yield_now();
    value.
keep[T](v: T): ((T) -> {Bool, T}) -> (item: T) -> {true, pause(v)}.
relay[T](v: T, f: (T) -> {Bool, T}): {Bool, T} -> f(v).
sibling(): String -> "first".
"#,
    );
    let mut calls = String::new();
    for i in 0..super::DOMAINS.len() {
        source.push_str(&format!(
            r#"check{i}(): Unit ->
    let a = Domains.left{i}();
    let b = Domains.right{i}();
    let {{captured, answer}} = relay(b, keep(a));
    assert(Domains.scalar{i}(answer));
    assert(answer == (if {{captured -> a; _ -> b}}));
    println(if {{captured -> "capture"; _ -> "argument"}}).
"#
        ));
        calls.push_str(&format!("check{i}();\n"));
    }
    source.push_str(&calls);
    source.push_str("println(sibling()).\n");
    let execute = |text: &str, kind: &str, sibling: &str| {
        super::fs::write(root.join("Reuse.terls"), text).unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args(["--timings", "--cache-dir", "cache", "run", "Reuse.terls"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{log}");
        let actual = String::from_utf8(output.stdout).unwrap();
        let mut lines = vec![kind; super::DOMAINS.len()];
        lines.push(sibling);
        assert_eq!(actual.lines().collect::<Vec<_>>(), lines);
        log.lines()
            .find(|line| line.contains("ir-reuse:"))
            .and_then(|line| {
                line.split_whitespace()
                    .find_map(|part| part.strip_prefix("reused="))
            })
            .unwrap_or_else(|| panic!("{log}"))
            .parse::<usize>()
            .unwrap()
    };
    assert_eq!(execute(&source, "capture", "first"), 0);
    let edited = source.replace("\"first\"", "\"second\"");
    assert!(execute(&edited, "capture", "second") > 0);
    let changed = edited.replace("{true, pause(v)}", "{false, pause(item)}");
    execute(&changed, "argument", "second");
}

#[test]
fn mutual_suspension_retains_each_pending_payload() {
    run_domains(
        r#"import std.vm.Process.
park[T](item: T): T -> let _p = Process.yield_now(); item.
left[T](n: Int, x: T, y: T): List[T] ->
    if {
        n == 0 -> [];
        _ -> let pending = park(x); let rest = right(n - 1, x, y); [pending | rest]
    }.
right[T](n: Int, x: T, y: T): List[T] ->
    if {
        n == 0 -> [];
        _ -> let pending = park(y); let rest = left(n - 1, x, y); [pending | rest]
    }.
"#,
        |i| {
            format!(
                r#"let values = if {{flag -> left(5, a, b); _ -> right(5, a, b)}};
    Domains.items{i}(values) and values == (if {{flag -> [a, b, a, b, a]; _ -> [b, a, b, a, b]}})"#
            )
        },
    );
}

#[test]
fn recursive_callback_suspension_preserves_live_payloads() {
    run_domains(
        r#"import std.vm.Process.
park[T](item: T): T -> let _p = Process.yield_now(); item.
retain[T](v: T): T -> v.
walk[T](n: Int, item: T, f: (T) -> T): T ->
    if {n == 0 -> item; _ -> retain(walk(n - 1, f(item), f))}.
"#,
        |i| {
            format!(
                r#"let x = if {{flag -> a; _ -> b}};
    let y = if {{flag -> b; _ -> a}};
    let first = walk(3, y, (v) -> park(x));
    let second = walk(3, first, (v) -> park(y));
    Domains.scalar{i}(first) and Domains.scalar{i}(second)
        and first == x and second == y"#
            )
        },
    );
}

#[test]
fn escaping_factories_preserve_projected_optional_bindings() {
    let source = format!(
        r#"import std.core.Option.{{Some, None}}.
{RELAY}struct Boxed[T] {{ value: T }}.
make[T](box: Boxed[T], enabled: Bool): ((T) -> T) ->
    let current = if {{enabled -> Some(box.value); _ -> None}};
    ((other: T) -> case current {{Some(item) -> item; None -> other}}).
"#
    );
    check(
        &[],
        &source,
        "let answer = relay(b, make(Boxed {value: a}, flag))",
    );
}

#[test]
fn escaping_factories_preserve_case_result_payloads() {
    let source = format!(
        r#"import std.core.Result.{{Ok, Err}}.
{RELAY}struct Boxed[T] {{ value: T }}.
make[T](box: Boxed[T], enabled: Bool): ((T) -> T) ->
    let current = case enabled {{true -> Ok(box.value); false -> Err("absent")}};
    ((other: T) -> case current {{Ok(item) -> item; Err(_) -> other}}).
"#
    );
    check(
        &[],
        &source,
        "let answer = relay(b, make(Boxed {value: a}, flag))",
    );
}

#[test]
fn constructor_payload_retains_captured_success_callback() {
    check(
        &[],
        r#"import std.core.Result.{Result, Ok, Err}.
wrap[T](chosen: T): Result[(T) -> T, Bool] -> Ok((_other: T) -> chosen).
"#,
        "let answer = case wrap(selected) { Ok(f) -> f(a); Err(_) -> b }",
    );
}

#[test]
fn constructor_payload_retains_captured_failure_callback() {
    check(
        &[],
        r#"import std.core.Result.{Result, Ok, Err}.
wrap[T](chosen: T): Result[Bool, (T) -> T] -> Err((_other: T) -> chosen).
"#,
        "let answer = case wrap(selected) { Err(f) -> f(b); Ok(_) -> a }",
    );
}

#[test]
fn constructor_payload_propagates_through_nested_variants() {
    check(
        &[],
        r#"import std.core.Result.{Result, Ok, Err}.
import std.core.Option.{Option, Some, None}.
wrap[T](chosen: T): Result[Option[(T) -> T], Bool] -> Ok(Some((_other: T) -> chosen)).
"#,
        "let answer = case wrap(selected) { Ok(Some(f)) -> f(a); _ -> b }",
    );
}
