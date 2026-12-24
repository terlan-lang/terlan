//! Exercise lexical bindings across guards, eager matches and callbacks.
use super::{fs, run, run_domains};

fn select(declarations: &str, expression: &str) {
    run_domains(declarations, |i| {
        format!(
            r#"let answer = {expression};
    Domains.scalar{i}(answer) and answer == (if {{ flag -> a; _ -> b }})"#
        )
    })
}

#[test]
fn parameter_aliases_preserve_value_domains() {
    select("choose[T]({left, right} = pair: {T, T}, flag: Bool): T -> if {flag and pair == {left, right} -> left; _ -> right}.\n", "choose({a, b}, flag)");
}

#[test]
fn guarded_function_heads_preserve_value_domains() {
    select("choose[T](pair: {T, T}, flag: Bool): T.\nchoose({left, _}, flag) where flag -> left;\nchoose({_, right}, _) -> right.\n", "choose({a, b}, flag)");
}

#[test]
fn callback_case_arms_preserve_value_domains() {
    select(
        "relay[T](value: T, f: (T) -> T): T -> f(value).\n",
        "case flag { true -> relay(a, (v) -> v); false -> relay(b, (v) -> v) }",
    );
}

const IDENTITY: &str = "identity[T](value: T): T -> value.\n";

#[test]
fn tuple_case_arguments_preserve_value_domains() {
    select(
        IDENTITY,
        "identity(case {flag, a, b} { {true, x, _} -> x; {false, _, y} -> y })",
    );
}

#[test]
fn stored_tuple_matches_preserve_value_domains() {
    select(IDENTITY,"let triple = {flag, a, b}; identity(case triple { {true, x, _} -> x; {false, _, y} -> y })");
}

#[test]
fn mixed_numeric_arms_preserve_runtime_kinds() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"import std.core.Unit.
identity[T](value: T): T -> value.
pick(flag: Bool): Number ->
    identity(case {flag, 1, 3.25} { {true, x, _} -> x; {false, _, y} -> y }).
integer(value: Number): Bool -> case value { n where is_type(n, Int) -> true; _ -> false }.
verify(flag: Bool): Bool ->
    let answer = identity(case {flag, 1, 3.25} { {true, x, _} -> x; {false, _, y} -> y });
    integer(answer) == flag and answer == pick(flag).
assert(verify(true)); assert(verify(false));
assert(integer(pick(true)));
assert(not integer(pick(false)));
assert(pick(true) == 1);
assert(pick(false) == 3.25);
Unit.
"#;
    fs::write(dir.path().join("Numeric.terls"), source).unwrap();
    for mode in ["check", "run"] {
        run(dir.path(), &[mode, "Numeric.terls"], true);
    }
}

const OBSERVE_ORDER: &str = r#"import std.vm.{Message, Process}.
mark[T](step: Int, value: T): T ->
    let owner = Process.current[Int]();
    let _sent = owner.send(Message.wrap[Int](step));
    value.
read(): Int -> Process.receive[Int]().unwrap().
"#;

#[test]
fn eager_case_operands_keep_source_order_across_value_domains() {
    let source = format!("{OBSERVE_ORDER}middle[T](one: T, two: T, three: T): T -> two.\n");
    run_domains(&source, |i| {
        format!(
            r#"let answer = middle(mark(1, a),
        case {{flag, a, b}} {{ {{true, x, _}} -> mark(2, x); {{false, _, y}} -> mark(2, y) }},
        mark(3, b));
    let _sentinel = mark(4, Unit);
    read() == 1 and read() == 2 and read() == 3 and read() == 4
        and Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
        )
    });
}

#[test]
fn structured_conditions_short_circuit_across_value_domains() {
    run_domains(OBSERVE_ORDER, |i| {
        format!(
            r#"let pair = {{a, b}};
    let left = flag and (case pair {{ {{x, _}} -> Domains.scalar{i}(mark(1, x)) }});
    let right = flag or (case pair {{ {{_, y}} -> Domains.scalar{i}(mark(2, y)) }});
    let _sentinel = mark(3, Unit);
    let expected = if {{flag -> 1; _ -> 2}};
    left == flag and right and read() == expected and read() == 3"#
        )
    });
}

#[test]
fn nested_suspending_calls_keep_each_argument_domain() {
    select(
        r#"import std.vm.Process.
pause[T](item: T): T -> let _p = Process.yield_now(); item.
pick[T](left: T, right: T, first: Bool): T ->
    let _p = Process.yield_now();
    if { first -> left; _ -> right }.
"#,
        "pause(pick(pause(a), pause(b), pause(flag)))",
    );
}

#[test]
fn sequential_suspending_cases_retain_prior_bindings() {
    select(
        r#"import std.vm.Process.
import std.core.Option.{Option, Some, None}.
pause[T](item: T): T -> let _p = Process.yield_now(); item.
read[T](value: T, ready: Bool): Option[T] ->
    let _p = Process.yield_now();
    if {ready -> Some(value); _ -> None}.
"#,
        r#"let first = case read(a, flag) { Some(x) -> pause(x); None -> pause(b) };
    let second = case read(b, not flag) { Some(y) -> pause(y); None -> pause(a) };
    if {first == second -> pause(first); _ -> if {flag -> b; _ -> a}}"#,
    );
}

#[test]
fn suspended_nested_lists_keep_records_after_an_empty_first_row() {
    select(
        r#"import std.vm.Process.
struct Cell[T] { item: T }.
choose[T](value: T, other: T): T ->
    let matrix = [[], [Cell {item: value}], []];
    let _p = Process.yield_now();
    case matrix {
        [[], [cell], []] -> cell.item;
        _ -> other
    }.
"#,
        "if {flag -> choose(a, b); _ -> choose(b, a)}",
    );
}

#[test]
fn discarded_suspended_cases_do_not_change_live_domains() {
    select(
        r#"import std.vm.Process.
retain[T](item: T, flag: Bool): T ->
    (if {flag -> let _p = Process.yield_now(); item; _ -> Unit};
     case flag {false -> let _q = Process.yield_now(); [item]; _ -> true};
     item).
"#,
        "retain(if {flag -> a; _ -> b}, flag)",
    );
}

#[test]
fn suspended_guards_retain_none_and_present_values() {
    select(
        r#"import std.vm.Process.
import std.core.Option.{Option, Some, None}.
ready(flag: Bool): Bool -> let _p = Process.yield_now(); flag.
guarded[T](value: T, skip: Bool): Option[T] ->
    when {true <- ready(true); true <- ready(skip)} else {_ -> Some(value)};
    None.
"#,
        "case guarded(a, not flag) {Some(x) -> x; None -> b}",
    );
}

#[test]
fn destructuring_distinct_literal_branches_keeps_the_common_payload() {
    select(
        "",
        "let pair = if {flag -> {1, a}; _ -> {2, b}}; let {_, payload} = pair; payload",
    );
}

#[test]
fn nested_destructuring_uses_every_compatible_product_branch() {
    select(
        "",
        "let pair = if {flag -> {1, {a, true}}; _ -> {2, {b, false}}}; let {_, {payload, _}} = pair; payload",
    );
}

fn open_pattern(ty: &str, pattern: &str, pack: &str) {
    super::run_domains(
        &format!(
            r#"import std.vm.Process.
match_value(item: {ty}, expected: Term): Bool ->
    let _yielded = Process.yield_now();
    case item {{ {pattern} -> value == expected; _ -> false }}.
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let packed = {pack};
    Domains.scalar{i}(chosen) and match_value(packed, chosen) and not match_value(false, chosen)"#
            )
        },
    );
}

#[test]
fn open_projection_keeps_the_tuple_payload_in_term() {
    open_pattern("Term", "{_, value}", "{flag, chosen}");
}

#[test]
fn open_projection_keeps_the_tuple_payload_in_dynamic() {
    open_pattern("Dynamic", "{_, value}", "{flag, chosen}");
}

#[test]
fn open_projection_keeps_the_list_payload_in_term() {
    open_pattern("Term", "[value]", "[chosen]");
}

#[test]
fn open_projection_keeps_the_list_payload_in_dynamic() {
    open_pattern("Dynamic", "[value]", "[chosen]");
}

fn reject_unproven_projection(pattern: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut invalid = String::from(
        r#"import provider.Domains.
import std.core.Unit.
import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
import std.collections.List.
"#,
    );
    for domain in ["Term", "Dynamic"] {
        for i in 0..super::DOMAINS.len() {
            let ty = super::caller_type(i);
            invalid.push_str(&format!(r#"wrong{domain}{i}(input: {domain}): List[{ty}] -> case input {{ {pattern} -> value; _ -> [Domains.left{i}()] }}.
"#));
        }
    }
    super::fs::write(root.join("Invalid.terls"), invalid + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    for domain in ["Term", "Dynamic"] {
        for i in 0..super::DOMAINS.len() {
            assert!(errors.contains(&format!("wrong{domain}{i}(")), "{errors}");
        }
    }
    assert_eq!(
        errors.matches("error[type_mismatch]").count(),
        2 * super::DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn unproven_projection_from_a_tuple_cannot_supply_a_typed_list() {
    reject_unproven_projection("{_, value}");
}

#[test]
fn unproven_projection_from_a_list_cannot_supply_a_typed_list() {
    reject_unproven_projection("[value]");
}

#[test]
fn open_projection_keeps_the_cons_payload_in_term() {
    open_pattern("Term", "[value | _]", "[chosen, chosen]");
}

#[test]
fn open_projection_keeps_the_cons_payload_in_dynamic() {
    open_pattern("Dynamic", "[value | _]", "[chosen, chosen]");
}
