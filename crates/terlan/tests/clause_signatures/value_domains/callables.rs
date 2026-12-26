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
    // Calls inside lambda bodies used to spend the expansion budget twice
    // at every level. Eight calls must remain eight for every payload.
    run_domains(
        "import std.vm.{Bytes, BitString}.\nimport std.core.Option.Option.\nimport std.core.Result.Result.\n",
        |i| {
            let ty = super::caller_type(i);
            let mut nested = "v7".to_string();
            for depth in (0..8).rev() {
                let input = if depth == 0 { "selected".to_string() } else {format!("v{}", depth-1)};
                nested = format!("((v{depth}: {ty}) -> {nested})({input})");
            }
            format!("let selected = if {{flag -> a; _ -> b}};\n    let answer = {nested};\n    Domains.scalar{i}(answer) and answer == selected")
        },
    );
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

/// A forwarded parameter can reach the same invocation via either branch.
/// The two factories share the ABI while capturing different payloads.
#[test]
fn forwarding_preserves_suspending_targets_in_each_argument_slot() {
    run_domains(
        r#"import std.vm.Process.
park[T](v: T): T -> let _p = Process.yield_now(); v.
invoke[T](item: T, f: (T) -> {Bool, T}): {Bool, T} -> f(item).
choose[T](flag: Bool, item: T, left: (T) -> {Bool, T}, right: (T) -> {Bool, T}): {Bool, T} ->
    if {flag -> invoke(item, left); _ -> invoke(item, right)}.
forward[T](flag: Bool, item: T, first: (T) -> {Bool, T}, second: (T) -> {Bool, T}): {Bool, T} ->
    choose(flag, item, second, first).
keep[T](v: T): ((T) -> {Bool, T}) -> (_item: T) -> {true, park(v)}.
other[T](v: T): ((T) -> {Bool, T}) -> (_item: T) -> {false, park(v)}.
"#,
        |i| {
            format!(
                r#"let {{tag, answer}} = forward(flag, b, other(b), keep(a));
    tag == flag and Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
            )
        },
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

fn captured_filter(body: &str) {
    check(
        &[],
        &format!(
            r#"import std.vm.Process.
struct Handler[T] {{ active: Bool, invoke: (T) -> T }}.
dispatch[T](entries: List[Handler[T]], input: T, fallback: T): T ->
    let callbacks = [entry.invoke | entry <- entries, entry.active];
    when {{ [handle] <- callbacks }} else {{ _ -> fallback }};
    {body}.
"#,
        ),
        r#"let enabled = Handler {active: true, invoke: (v) -> if {flag -> v; _ -> b}};
    let disabled = Handler {active: false, invoke: (_v) -> b};
    let answer = dispatch([disabled, enabled], a, b)"#,
    );
}

#[test]
fn captured_filter_retains_the_selected_closure() {
    captured_filter("handle(input)");
}

#[test]
fn captured_filter_preserves_the_selected_closure_after_suspension() {
    captured_filter("let _parked = Process.yield_now(); handle(input)");
}

#[test]
fn captured_filter_wraps_the_selected_closure() {
    captured_filter("let forward = ((v: T) -> handle(v)); forward(input)");
}

#[test]
fn captured_filter_infers_the_input_from_an_earlier_fallback() {
    check(
        &[],
        "struct Handler[T] { invoke: (T) -> T }.\n",
        r#"let enabled = Handler {invoke: (v) -> if {not flag -> b; _ -> v}};
    let handle = enabled.invoke;
    let answer = handle(a)"#,
    );
}

#[test]
fn captured_filter_rejects_recursive_inputs_inside_a_list() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut invalid = String::from(
        "import provider.Domains.\nimport std.core.Unit.\nstruct Handler[T] { invoke: (T) -> T }.\n",
    );
    for i in 0..super::DOMAINS.len() {
        invalid.push_str(&format!(
            r#"reject{i}(flag: Bool): Bool ->
    let captured = Domains.left{i}();
    let invalid = Handler {{invoke: (v) -> if {{flag -> v; _ -> [{{captured, v}}]}}}};
    flag.
"#
        ));
    }
    super::fs::write(root.join("Invalid.terls"), invalid + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    assert_eq!(
        errors.matches("recursive type").count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn captured_filter_rejects_specializing_a_declared_input() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut invalid = String::from(
        "import provider.Domains.\nimport std.core.Unit.\nstruct Handler[T] { invoke: (T) -> T }.\n",
    );
    for i in 0..super::DOMAINS.len() {
        invalid.push_str(&format!(
            r#"reject{i}[T](flag: Bool): Handler[T] ->
    let captured = Domains.left{i}();
    Handler {{invoke: (v: T) -> if {{flag -> v; _ -> [captured]}}}}.
"#
        ));
    }
    super::fs::write(root.join("Invalid.terls"), invalid + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    assert_eq!(
        errors.matches("remain independent").count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn captured_filter_return_drives_a_generic_function() {
    check(
        &[],
        "keep[T](f: (T) -> T): (T) -> T -> f.\n",
        r#"let handle = keep((v) -> if {flag -> v; _ -> b});
    let answer = handle(a)"#,
    );
}

#[test]
fn captured_filter_reordered_fields_supply_the_input_type() {
    check(
        &[],
        "struct Handler[T] { initial: T, invoke: (T) -> T }.\n",
        r#"let enabled = Handler {invoke: (v) -> if {flag -> v; _ -> b}, initial: a};
    let handle = enabled.invoke;
    let answer = handle(enabled.initial)"#,
    );
}

#[test]
fn captured_filter_uses_a_constant_callback_result() {
    check(
        &[],
        "struct Handler[T] { invoke: (T) -> T }.\n",
        r#"let enabled = Handler {invoke: (_v) -> selected};
    let handle = enabled.invoke;
    let answer = handle(a)"#,
    );
}

#[test]
fn captured_match_returns_the_input_or_a_fallback() {
    check(
        &[],
        "struct Handler[T] { invoke: (T) -> T }.\n",
        r#"let enabled = Handler {invoke: (v) -> case flag { true -> v; false -> b }};
    let handle = enabled.invoke;
    let answer = handle(a)"#,
    );
}

#[test]
fn captured_match_preserves_a_rebound_input() {
    check(
        &[],
        "struct Handler[T] { invoke: (T) -> T }.\n",
        r#"let enabled = Handler {invoke: (v) -> case v { copy -> if {flag -> copy; _ -> b} }};
    let handle = enabled.invoke;
    let answer = handle(a)"#,
    );
}

fn captured_alias(setup: &str) {
    check(
        &[],
        "struct Handler[T] { invoke: (T) -> T }.\n",
        &format!(
            r#"let closure = ((v) -> if {{flag -> v; _ -> b}});
    {setup};
    let handle = enabled.invoke;
    let answer = handle(a)"#
        ),
    );
}

#[test]
fn captured_alias_direct_binding() {
    captured_alias("let enabled = Handler {invoke: closure}");
}

#[test]
fn captured_alias_copied_binding() {
    captured_alias("let next = closure; let enabled = Handler {invoke: next}");
}

#[test]
fn captured_alias_rebound_after_suspension() {
    check(
        &[],
        "import std.vm.Process.\nstruct Handler[T] { invoke: (T) -> T }.\n",
        r#"let closure = ((v) -> if {flag -> v; _ -> b});
    let _yielded = Process.yield_now();
    let enabled = Handler {invoke: closure};
    let handle = enabled.invoke;
    let answer = handle(a)"#,
    );
}

#[test]
fn captured_alias_in_generic_function() {
    check(
        &[],
        "keep[T](f: (T) -> T): (T) -> T -> f.\n",
        r#"let closure = ((v) -> if {flag -> v; _ -> b});
    let handle = keep(closure);
    let answer = handle(a)"#,
    );
}

#[test]
fn captured_alias_across_an_imported_generic_call() {
    check(
        &[(
            "Relay",
            "module provider.Relay.\npub keep[T](f: (T) -> T): (T) -> T -> f.\n",
        )],
        "import provider.Relay.\n",
        r#"let closure = ((v) -> if {flag -> v; _ -> b});
    let handle = Relay.keep(closure);
    let answer = handle(a)"#,
    );
}

#[test]
fn captured_alias_snapshots_the_original_binding_before_shadowing() {
    check(
        &[],
        "struct Handler[T] { invoke: (T) -> T }.\n",
        r#"let fallback = b;
    let closure = ((v) -> if {flag -> v; _ -> fallback});
    let enabled = case a { fallback -> Handler {invoke: closure} };
    let handle = enabled.invoke;
    let answer = handle(a)"#,
    );
}

#[test]
fn captured_alias_shared_with_a_list_keeps_its_capture() {
    check(
        &[],
        r#"struct Handler[T] { invoke: (T) -> T }.
store[T](flag: Bool, first: T, other: T): T ->
    let closure = ((v: T) -> if {flag -> v; _ -> other});
    let enabled = Handler {invoke: closure};
    let copies = [closure];
    when { [copy] <- copies } else { _ -> other };
    let handle = enabled.invoke;
    handle(copy(first)).
"#,
        "let answer = store(flag, a, b)",
    );
}

#[test]
fn captured_alias_in_a_conditional_record_keeps_each_branch() {
    check(
        &[],
        "struct Handler[T] { invoke: (T) -> T }.\n",
        r#"let first = ((v) -> if {flag -> v; _ -> a});
    let last = ((v) -> if {flag -> v; _ -> b});
    let enabled = if {flag -> Handler {invoke: first}; _ -> Handler {invoke: last}};
    let handle = enabled.invoke;
    let answer = handle(a)"#,
    );
}

#[test]
fn captured_alias_case_record_resolves_reordered_fields_by_name() {
    check(
        &[],
        "struct Handler[T] { value: T, invoke: (T) -> T }.\n",
        r#"let fallback = b;
    let closure = ((v) -> if {flag -> v; _ -> fallback});
    let enabled = case a { fallback -> Handler {invoke: closure, value: fallback} };
    let handle = enabled.invoke;
    let answer = handle(enabled.value)"#,
    );
}

fn parallel_factories(producer: &str, consumer: &str) {
    let source = |owner: &str, selected: &str| {
        format!(
            r#"module provider.{owner}.
import std.vm.Process.
select[T](left: T, right: T): T -> let _p = Process.yield_now(); {selected}.
pub choose[T](left: T, right: T): (() -> T) ->
    {producer}.
"#
        )
    };
    run_with_modules(
        &[
            ("Left", &source("Left", "left")),
            ("Right", &source("Right", "right")),
        ],
        "import provider.Left.\nimport provider.Right.\nimport std.vm.Process.\n",
        |i| {
            format!(
                r#"let first = Left.choose(a, b);
    let last = Right.choose(a, b);
    {consumer};
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn same_named_factories_keep_module_specific_lifted_callbacks() {
    parallel_factories(
        "() -> select(left, right)",
        "let answer = if {flag -> first(); _ -> last()}",
    );
}

#[test]
fn same_named_factories_keep_private_targets_after_a_join() {
    parallel_factories(
        "() -> select(left, right)",
        "let chosen = if {flag -> first; _ -> last}; let answer = chosen()",
    );
}

#[test]
fn same_named_factories_survive_a_suspension_before_dispatch() {
    parallel_factories(
        "let v = select(left, right); () -> v",
        "let _p = Process.yield_now(); let answer = if {flag -> first(); _ -> last()}",
    );
}

#[test]
fn same_named_factories_keep_the_selected_callback_in_a_list() {
    parallel_factories(
        "() -> select(left, right)",
        "let items = [first, last]; let answer = case items { [f, g] -> if {flag -> f(); _ -> g()}; _ -> a }",
    );
}

fn plain_handler(select: &str, invoke: &str) {
    super::run_domain_cases(
        0..super::DOMAINS.len(),
        &[],
        "struct Handler[T] { invoke: (T) -> T }.\n",
        |_| {
            format!(
                r#"let fallback = b;
    let closure = ((v) -> if {{flag -> v; _ -> fallback}});
    let enabled = {select};
    let answer = {invoke};
    answer == (if {{flag -> a; _ -> b}})"#
            )
        },
        false,
    );
}

#[test]
fn plain_handler_survives_pattern_shadowing_without_overloads() {
    plain_handler(
        "case a { fallback -> Handler {invoke: closure} }",
        "let handle = enabled.invoke; handle(a)",
    );
}

#[test]
fn plain_handler_projects_a_callback_without_overloads() {
    plain_handler(
        "case a { fallback -> Handler {invoke: closure} }",
        "enabled.invoke(a)",
    );
}

#[test]
fn plain_handler_keeps_the_branch_layout_without_overloads() {
    plain_handler(
        "if {flag -> Handler {invoke: ((v) -> if {flag -> a; _ -> v})}; _ -> Handler {invoke: closure}}",
        "let handle = enabled.invoke; handle(if {flag -> b; _ -> a})",
    );
}

#[test]
fn qualified_callable_in_a_local_preserves_the_provider_type() {
    run_domains("", |i| {
        format!(
            r#"let value = if {{flag -> a; _ -> b}};
    let inspect = Domains.protect{i};
    inspect(value)"#
        )
    });
}

#[test]
fn qualified_callable_keeps_the_result_after_branch_selection() {
    run_domains("", |i| {
        format!(
            r#"let read = if {{flag -> Domains.left{i}; _ -> Domains.right{i}}};
    let answer = read();
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
        )
    });
}

fn qualified_parameter(overloaded: bool) {
    run_domains(
        "check_value[T](value: T, inspect: (T) -> Bool): Bool -> inspect(value).\n",
        |i| {
            // Both overloads can accept an unconstrained Dynamic. Give it a
            // unique predicate here and exercise its ambiguity separately.
            let name = if overloaded && super::DOMAINS[i].0 != "Dynamic" {
                "scalar"
            } else {
                "protect"
            };
            format!(
                r#"let value = if {{flag -> a; _ -> b}};
    check_value(value, Domains.{name}{i})"#
            )
        },
    );
}

#[test]
fn qualified_callable_supplies_an_imported_predicate() {
    qualified_parameter(false);
}

#[test]
fn qualified_callable_selects_the_contextual_overload() {
    let mut routes = String::from(
        r#"module provider.Routes.
import provider.Domains.
import std.core.Unit.
import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
import std.collections.List.
"#,
    );
    for i in 0..super::DOMAINS.len() {
        let ty = super::caller_type(i);
        routes.push_str(&format!(
            r#"pub inspect{i}(value: List[{ty}]): Bool -> false.
pub inspect{i}(value: {{Bool, {ty}}}): Bool -> true.
"#
        ));
    }
    run_with_modules(&[("Routes", &routes)],"import provider.Routes.\ncheck_value[T](value: T, inspect: (T) -> Bool): Bool -> inspect(value).\n", |i| format!(r#"let value = if {{flag -> a; _ -> b}};
    check_value({{flag, value}}, Routes.inspect{i}) and not check_value([value], Routes.inspect{i})"#));
}

#[test]
fn qualified_callable_rejects_an_ambiguous_dynamic_argument() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let i = super::DOMAINS
        .iter()
        .position(|(ty, ..)| *ty == "Dynamic")
        .unwrap();
    super::fs::write(
        root.join("Invalid.terls"),
        format!(
            r#"import provider.Domains.
import std.core.Unit.
check_value[T](value: T, inspect: (T) -> Bool): Bool -> inspect(value).
bad(): Bool -> check_value(Domains.left{i}(), Domains.scalar{i}).
Unit.
"#
        ),
    )
    .unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    assert!(
        errors.contains(&format!("Domains.scalar{i}")) && errors.contains("ambiguous"),
        "{errors}"
    );
}

#[test]
fn qualified_callable_uses_the_declared_domain_for_scalar_overloads() {
    qualified_parameter(true);
}

#[test]
fn sibling_callbacks_keep_separate_captures_in_one_owner() {
    run_domains(
        r#"struct Endpoint[T] { handle: () -> T }.
consume[T](endpoint: Endpoint[T]): T -> endpoint.handle().
"#,
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let values = [consume(Endpoint {{handle: (() -> selected)}}),
                  consume(Endpoint {{handle: (() -> b)}}),
                  consume(Endpoint {{handle: (() -> selected)}})];
    Domains.items{i}(values) and values == [selected, b, selected]"#
            )
        },
    );
}

#[test]
fn suspended_sibling_operands_preserve_position_and_capture_types() {
    run_domains(
        r#"import std.vm.Process.
struct Reads[T] { first: T, second: T, third: T }.
park[T](v: T): T -> let _wait = Process.yield_now(); v.
"#,
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let reads = Reads {{first: park(a), second: park(selected), third: park(b)}};
    let values = [reads.first, park(reads.second), park(reads.third), park(a)];
    Domains.items{i}(values) and values == [a, selected, b, a]"#
            )
        },
    );
}

#[test]
fn plain_handler_joins_stored_and_inline_callbacks_in_either_order() {
    plain_handler(
        "if {not flag -> Handler {invoke: closure}; _ -> Handler {invoke: ((v) -> if {flag -> a; _ -> v})}}",
        "let handle = enabled.invoke; handle(if {flag -> b; _ -> a})",
    );
}

#[test]
fn plain_handler_joins_stored_and_inline_callbacks_after_a_match() {
    plain_handler(
        "case flag {true -> Handler {invoke: ((v) -> if {flag -> a; _ -> v})}; _ -> Handler {invoke: closure}}",
        "let handle = enabled.invoke; handle(if {flag -> b; _ -> a})",
    );
}

#[test]
fn sibling_callbacks_resume_in_order_when_one_target_can_park() {
    run_domains(
        r#"import std.vm.Process.
struct Endpoint[T] { handle: () -> T }.
consume[T](endpoint: Endpoint[T]): T -> endpoint.handle().
park[T](v: T): T -> let _wait = Process.yield_now(); v.
"#,
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let values = [consume(Endpoint {{handle: (() -> a)}}),
                  consume(Endpoint {{handle: (() -> park(selected))}}),
                  consume(Endpoint {{handle: (() -> b)}}),
                  consume(Endpoint {{handle: (() -> park(a))}})];
    Domains.items{i}(values) and values == [a, selected, b, a]"#
            )
        },
    );
}
