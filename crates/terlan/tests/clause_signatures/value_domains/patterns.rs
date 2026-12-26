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

// Both exits are open in the checker. A single specialization can return
// either the projected payload or its enclosing value, even after yielding.
fn open_projection_result(domain: &str, pattern: &str, pack: &str) {
    super::run_domains(
        &format!(
            r#"import std.vm.Process.
extract(item: {domain}, project: Bool): {domain} ->
    let _yielded = Process.yield_now();
    case item {{ {pattern} where project -> value; _ -> item }}.
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let packed = {pack};
    Domains.scalar{i}(chosen) and extract(packed, true) == chosen and extract(packed, false) == packed"#
            )
        },
    );
}

#[test]
fn open_return_tuple_projection_or_input_in_term() {
    open_projection_result("Term", "{_, value}", "{flag, chosen}");
}

#[test]
fn open_return_tuple_projection_or_input_in_dynamic() {
    open_projection_result("Dynamic", "{_, value}", "{flag, chosen}");
}

#[test]
fn open_return_list_projection_or_input_in_term() {
    open_projection_result("Term", "[value]", "[chosen]");
}

#[test]
fn open_return_list_projection_or_input_in_dynamic() {
    open_projection_result("Dynamic", "[value]", "[chosen]");
}

#[test]
fn open_return_record_projection_or_input_in_term() {
    open_projection_result("Term", "{field: value}", "{field: chosen}");
}

#[test]
fn open_return_record_projection_or_input_in_dynamic() {
    open_projection_result("Dynamic", "{field: value}", "{field: chosen}");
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

#[test]
fn open_keyed_structural_payload_in_term() {
    open_pattern("Term", "{field: value}", "{field: chosen}");
}

#[test]
fn open_keyed_structural_payload_in_dynamic() {
    open_pattern("Dynamic", "{field: value}", "{field: chosen}");
}

#[test]
fn open_keyed_rejects_unproven_payloads() {
    reject_unproven_projection("{field: value}");
}

fn keyed_input(ty: &str, pattern: &str, stored: &str, other: &str) {
    super::run_domains(
        &format!(
            r#"import std.vm.Process.
import std.collections.Map.
struct Packet {{ field: Term }}.
struct Other {{ field: Term }}.
matches(item: {ty}, expected: Term): Bool ->
    let _yielded = Process.yield_now();
    case item {{ {pattern} -> value == expected; _ -> false }}.
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let packed = {stored};
    let other = {other};
    Domains.scalar{i}(chosen) and matches(packed, chosen) and not matches(other, chosen)"#
            )
        },
    );
}

#[test]
fn open_keyed_nominal_record_and_scalar() {
    keyed_input(
        "Term",
        "Packet {field: value}",
        "Packet {field: chosen}",
        "false",
    );
}

#[test]
fn open_keyed_two_nominal_record_owners() {
    keyed_input(
        "Dynamic",
        "Packet {field: value}",
        "Packet {field: chosen}",
        "Other {field: chosen}",
    );
}

#[test]
fn open_keyed_disjoint_structural_keys() {
    keyed_input(
        "Term",
        "{field: value}",
        "{field: chosen}",
        "{other: chosen}",
    );
}

#[test]
fn open_keyed_map_and_scalar() {
    keyed_input(
        "Dynamic",
        "{field: value}",
        "Map[String, Term]({\"field\", chosen})",
        "false",
    );
}

#[test]
fn open_keyed_map_with_a_missing_key() {
    keyed_input(
        "Term",
        "{field: value}",
        "Map[String, Term]({\"field\", chosen})",
        "Map[String, Term]({\"other\", chosen})",
    );
}

#[test]
fn open_keyed_rejects_an_unresolved_nominal_type_argument() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    super::fs::write(
        root.join("Invalid.terls"),
        r#"import std.core.Unit.
struct Packet[T] { field: T }.
unpack(input: Term): Term -> case input { Packet {field: value} -> value; _ -> input }.
Unit.
"#,
    )
    .unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    assert!(
        errors.contains("requires a concrete type argument"),
        "{errors}"
    );
}

#[test]
fn open_keyed_closed_map_and_scalar() {
    keyed_input(
        "Term",
        "{field: value}",
        "Map({\"field\", chosen})",
        "false",
    );
}

#[test]
fn open_keyed_closed_map_missing_key() {
    keyed_input(
        "Term",
        "{field: value}",
        "Map({\"field\", chosen})",
        "Map({\"other\", chosen})",
    );
}

fn explicit_open(domain: &str, expression: &str) {
    super::run_domains(
        r#"import std.vm.Process.
import std.collections.Map.
import std.core.Option.{Some, None}.
pass[T](v: T): T -> let _p = Process.yield_now(); v.
pair[T](v: {String, T}): T -> let {_, value} = v; pass(value).
"#,
        |i| {
            let code = expression.replace('$', domain);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let answer = {code};
    Domains.scalar{i}(chosen) and answer == chosen"#
            )
        },
    );
}

#[test]
fn explicit_open_direct_term() {
    explicit_open("Term", "pass[$](chosen)");
}

#[test]
fn explicit_open_pair_dynamic() {
    explicit_open("Dynamic", "pair[$]({\"key\", chosen})");
}

#[test]
fn explicit_open_list_term() {
    explicit_open(
        "Term",
        "case List[$](chosen) {[value] -> value; _ -> false}",
    );
}

#[test]
fn explicit_open_map_dynamic() {
    explicit_open(
        "Dynamic",
        "case Map[String, $]({\"key\", chosen}).get(\"key\") {Some(value) -> value; None -> false}",
    );
}

#[test]
fn explicit_open_map_with_an_explicit_cast() {
    explicit_open("Term", "case Map[String, $]({\"key\", chosen as $}).get(\"key\") {Some(value) -> value; None -> false}");
}

#[test]
fn explicit_open_map_checks_present_and_absent_values() {
    super::run_domains(
        r#"import std.collections.Map.
import std.core.Option.{Some, None}.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let entries = Map[String, Term]({{"key", chosen}});
    let present = case entries.get("key") {{Some(value) -> value == chosen; None -> false}};
    let missing = case entries.get("missing") {{Some(_) -> false; None -> true}};
    Domains.scalar{i}(chosen) and present and missing"#
            )
        },
    );
}

fn open_join(domain: &str, expression: &str) {
    super::run_domains(
        &format!(
            r#"import std.vm.Process.
import std.core.Option.{{Some, None}}.
struct Parcel {{ payload: {domain} }}.
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let parcel = Parcel {{payload: chosen}};
    let _yielded = Process.yield_now();
    let answer = {expression};
    Domains.scalar{i}(chosen) and (if {{flag -> answer == chosen; _ -> answer == false}})"#
            )
        },
    );
}

#[test]
fn open_join_field_and_scalar_in_if() {
    open_join("Term", "if {flag -> parcel.payload; _ -> false}");
}

#[test]
fn open_join_scalar_and_field_in_if() {
    open_join("Dynamic", "if {not flag -> false; _ -> parcel.payload}");
}

#[test]
fn open_join_projected_field_and_scalar_in_case() {
    open_join(
        "Term",
        "case (if {flag -> Some(parcel); _ -> None}) {Some(p) -> p.payload; None -> false}",
    );
}

#[test]
fn open_join_scalar_and_projected_field_in_case() {
    open_join(
        "Dynamic",
        "case (if {flag -> Some(parcel); _ -> None}) {None -> false; Some(p) -> p.payload}",
    );
}

#[test]
fn open_join_protected_result_and_handler() {
    open_join(
        "Term",
        "try (1 div (if {flag -> 1; _ -> 0})) { _ -> parcel.payload catch _ -> false }",
    );
}

#[test]
fn open_join_uses_the_same_domain_after_a_generic_call() {
    explicit_open(
        "Dynamic",
        "case List[$](chosen) {[value] -> value; _ -> false}",
    );
}

#[test]
fn open_join_preserves_a_when_continuation() {
    open_join(
        "Term",
        "(when {true <- flag} else {_ -> false}; parcel.payload)",
    );
}

#[test]
fn open_join_keeps_nested_branches_and_evaluation_order() {
    open_join(
        "Dynamic",
        "if {not flag -> false; flag -> parcel.payload; _ -> 17}",
    );
}

#[test]
fn open_join_preserves_a_suspending_guard_and_handler() {
    open_join("Term", "try (1 div (if {flag -> 1; _ -> 0})) { _ -> parcel.payload catch _ -> false after 0 -> Process.yield_now() }");
}

#[test]
fn open_join_preserves_a_nested_source_record() {
    open_join(
        "Term",
        "case Some(parcel) { Some(p) -> if {flag -> p.payload; _ -> false}; None -> false }",
    );
}

fn join_source(domain: &str, expression: &str) {
    super::run_domains(
        &format!(
            r#"import std.vm.Process.
import std.core.Option.{{Some, None}}.
struct Parcel {{ payload: {domain} }}.
park[T](v: T): T -> let _p = Process.yield_now(); v.
choose[T](flag: Bool, p: Parcel, fallback: T): {domain} ->
    {expression}.
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let answer = choose(flag, Parcel {{payload: chosen}}, b);
    Domains.scalar{i}(chosen) and answer == chosen"#
            )
        },
    );
}

#[test]
fn control_evidence_spans_a_generic_fallback() {
    join_source("Term", "if {flag -> p.payload; _ -> fallback}");
}

#[test]
fn control_evidence_spans_a_generic_suspending_call() {
    join_source("Dynamic", "if {flag -> p.payload; _ -> park(fallback)}");
}

#[test]
fn control_evidence_spans_record_projection_after_resume() {
    join_source("Term", "case park(if {flag -> Some(p); _ -> None}) {Some(found) -> found.payload; None -> fallback}");
}

#[test]
fn control_evidence_spans_the_protected_and_recovered_results() {
    join_source(
        "Dynamic",
        "try 1 div (if {flag -> 1; _ -> 0}) { _ -> p.payload catch _ -> park(fallback) }",
    );
}

fn joined_domains(expression: &str) {
    super::run_domains(
        r#"import std.vm.Process.
struct Parcel { payload: Term, fallback: Dynamic }.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let parcel = Parcel {{payload: a, fallback: b}};
    let _yielded = Process.yield_now();
    let answer = {expression};
    Domains.scalar{i}(chosen) and answer == chosen"#
            )
        },
    );
}

#[test]
fn call_evidence_joins_term_and_dynamic() {
    joined_domains("if {flag -> parcel.payload; _ -> parcel.fallback}");
}

#[test]
fn call_evidence_joins_dynamic_and_term() {
    joined_domains("if {not flag -> parcel.fallback; _ -> parcel.payload}");
}

fn open_forward(domain: &str, expression: &str) {
    super::run_domains(
        &format!(
            r#"import std.vm.Process.
keep[T](v: T): T -> v.
later[T](v: T): T -> let _p = Process.yield_now(); v.
relay(value: {domain}): {domain} -> {expression}.
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let answer = relay(chosen);
    Domains.scalar{i}(chosen) and answer == chosen"#
            )
        },
    );
}

#[test]
fn open_forward_dynamic_does_not_bind_the_producer() {
    open_forward("Dynamic", "keep(value)");
}

#[test]
fn open_forward_term_does_not_bind_the_producer() {
    open_forward("Term", "keep(value)");
}

#[test]
fn open_forward_nested_calls_survive_suspension() {
    open_forward("Dynamic", "later(keep(value))");
}

#[test]
fn open_forward_preserves_an_explicit_open_producer() {
    open_forward("Term", "later[Term](keep(value))");
}

#[test]
fn open_forward_tuple_payload_keeps_its_source_type() {
    super::run_domains(
        r#"wrap[T](v: T): {Bool, T} -> {true, v}.
relay(value: Dynamic): {Bool, Dynamic} -> wrap(value).
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let {{present, answer}} = relay(chosen);
    present and Domains.scalar{i}(chosen) and answer == chosen"#
            )
        },
    );
}

#[test]
fn open_forward_keeps_independent_result_binders() {
    super::run_domains(
        r#"import std.core.Result.{Result, Ok, Err}.
wrap[T, E](v: T): Result[T, E] -> Ok(v).
relay(value: Dynamic): Result[Dynamic, String] -> wrap(value).
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    case relay(chosen) {{ Ok(answer) -> Domains.scalar{i}(chosen) and answer == chosen; Err(_) -> false }}"#
            )
        },
    );
}

#[test]
fn open_forward_keeps_independent_product_binders() {
    super::run_domains(
        r#"import std.core.Option.{Option, Some, None}.
wrap[T, E](v: T): {T, Option[E]} -> {v, None}.
relay(value: Term): {Term, Option[String]} -> wrap(value).
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let {{answer, extra}} = relay(chosen);
    Domains.scalar{i}(chosen) and answer == chosen and extra == None"#
            )
        },
    );
}
