//! Exercise the typed result of a deferred plan after actor suspension.
use super::run_domains;

fn observe(declarations: &str, expression: &str) {
    run_domains(declarations, |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let observed = {expression};
    Domains.scalar{i}(observed) and observed == chosen"#
        )
    });
}

#[test]
fn parameter_carried_effects_preserve_value_domains() {
    observe(
        r#"import std.core.Effect.
import std.vm.Process.
execute[T](plan: Effect[T]): T ->
    let _parked = Process.yield_now();
    plan.run().
"#,
        "execute(Effect.succeed(chosen))",
    );
}

#[test]
fn nested_suspending_effect_callbacks_preserve_value_domains() {
    observe(
        r#"import std.core.Effect.
import std.vm.Process.
park[T](item: T): T -> let _parked = Process.yield_now(); item.
nested[T](item: T): T -> Effect.succeed(item).map((v) -> park(v)).run().
apply[T](value: T): T -> Effect.succeed(value).map((v) -> nested(v)).run().
"#,
        "apply(chosen)",
    );
}

#[test]
fn direct_mapped_descriptors_preserve_value_domains() {
    observe(
        r#"import std.core.Effect.
import std.core.Effect.{Mapped}.
import std.vm.Process.
plan[T](input: Effect[T], mapper: (T) -> T): Effect[T] -> Mapped(input, mapper).
replace[T](input: T, output: T): T ->
    let effect = plan(Effect.succeed(input), (_v) -> let _parked = Process.yield_now(); output);
    effect.run().
"#,
        "replace(if {flag -> b; _ -> a}, chosen)",
    );
}

#[test]
fn direct_flat_map_descriptors_preserve_value_domains() {
    observe(
        r#"import std.core.Effect.
import std.core.Effect.{FlatMap}.
import std.vm.Process.
plan[T](input: Effect[T], next: (T) -> Effect[T]): Effect[T] -> FlatMap(input, next).
replace[T](input: T, output: T): T ->
    let effect = plan(Effect.succeed(input), (_v) ->
        let _parked = Process.yield_now(); Effect.succeed(output));
    effect.run().
"#,
        "replace(if {flag -> b; _ -> a}, chosen)",
    );
}

#[test]
fn deferred_guards_filter_values_after_suspension() {
    run_domains(
        r#"import std.core.{Effect, GuardResult}.
import std.vm.Process.
accept[T](item: T, expected: T): Effect[Bool] ->
    Effect.succeed(item).map((value) -> let _parked = Process.yield_now(); value == expected).
filter[T](items: List[T], expected: T): Effect[List[T]] ->
    [item | item <- items, accept(item, expected)].
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let kept = filter([a,b], chosen).run();
    let expected = if {{a == b -> [a,b]; _ -> [chosen]}};
    Domains.items{i}(kept) and kept == expected"#
            )
        },
    );
}

#[test]
fn completed_effect_results_preserve_value_domains() {
    observe("import std.core.Effect.\n", "Effect.succeed(chosen).run()");
}

#[test]
fn completed_effect_lists_preserve_value_domains() {
    run_domains("import std.core.Effect.\n", |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let kept = Effect.succeed([chosen]).run();
    Domains.items{i}(kept) and kept == [chosen]"#
        )
    });
}

#[test]
fn flat_map_to_a_shared_result_discriminates_child_plans() {
    run_domains(
        r#"import std.core.Effect.
import std.vm.Process.
matches[T](input: T, expected: T): Effect[Bool] ->
    Effect.succeed(input).flat_map((value) ->
        let _parked = Process.yield_now(); Effect.succeed(value == expected)).
"#,
        |_| {
            String::from(
                r#"let chosen = if {flag -> a; _ -> b};
    let matched = matches(chosen, a).run();
    matched == (chosen == a)"#,
            )
        },
    );
}

#[test]
fn deep_plans_preserve_every_step_and_payload_across_value_domains() {
    run_domains(
        r#"import std.core.Effect.
build[T](depth: Int, plan: Effect[{Int, T}]): Effect[{Int, T}] ->
    case depth {
        0 -> plan;
        _ -> build(depth - 1, plan.map((pair) ->
            let {count, item} = pair; {count + 1, item}))
    }.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let {{count, item}} = build(512, Effect.succeed({{0, chosen}})).run();
    count == 512 and Domains.scalar{i}(item) and item == chosen"#
            )
        },
    );
}

const ITERABLE: &str = r#"import std.collections.{Iterable, Map, Set}.
import std.core.{Effect, GuardResult}.
import std.vm.Process.
"#;

fn traversal(definition: &str, expression: &str) {
    run_domains(&format!("{ITERABLE}{definition}\n"), |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let kept = {expression};
    Domains.items{i}(kept) and kept == [chosen]"#
        )
    });
}

#[test]
fn traversal_binds_a_map_value_after_matching_its_key() {
    traversal(
        "",
        "[v | {key, v} <- Map({true, a}, {false, b}), key == flag]",
    );
}

#[test]
fn traversal_keeps_the_set_element_contract() {
    traversal("", "[v | v <- Set(a, b), v == chosen]");
}

#[test]
fn traversal_uses_an_iterable_bound_for_list_elements() {
    traversal(
        "read[C: Iterable[T], T](items: C): List[T] -> [v | v <- items].",
        "read([chosen])",
    );
}

#[test]
fn traversal_uses_an_iterable_bound_for_set_elements() {
    traversal(
        "read[C: Iterable[T], T](items: C): List[T] -> [v | v <- items].",
        "read(Set(chosen))",
    );
}

#[test]
fn traversal_projects_an_iterable_pair_through_a_bound() {
    traversal("read[C: Iterable[{Bool, T}], T](items: C, key: Bool): List[T] -> [v | {k, v} <- items, k == key].", "read(Map({true, a}, {false, b}), flag)");
}

#[test]
fn traversal_runs_deferred_map_guards_over_both_bindings() {
    traversal(
        r#"accept(key: Bool, flag: Bool): Effect[Bool] ->
    Effect.succeed(key).map((value) -> let _wait = Process.yield_now(); value == flag).
read[T](items: Map[Bool, T], flag: Bool): Effect[List[T]] ->
    [v | {k, v} <- items, accept(k, flag)]."#,
        "read(Map({true, a}, {false, b}), flag).run()",
    );
}

#[test]
fn traversal_runs_deferred_guards_in_nested_source_order() {
    run_domains(
        &format!(
            r#"{ITERABLE}
accept[T](item: T, expected: T): Effect[Bool] ->
    Effect.succeed(item).map((v) -> let _wait = Process.yield_now(); v == expected).
read[T](items: List[T], expected: T): Effect[List[T]] ->
    [v | key <- items, v <- items, accept(key, expected)].
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let plan = read([a,b], chosen);
    let first = plan.run();
    let second = plan.run();
    let expected = if {{a == b -> [a,b,a,b]; _ -> [a,b]}};
    Domains.items{i}(first) and first == expected and second == first"#
            )
        },
    );
}

fn reject_traversals(declaration: impl Fn(usize, &str) -> String, cause: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut invalid = format!(
        "import provider.Domains.\nimport std.core.Unit.\nimport std.core.Option.{{Option}}.\nimport std.core.Result.{{Result}}.\nimport std.vm.{{Bytes, BitString}}.\n{ITERABLE}"
    );
    for i in 0..super::DOMAINS.len() {
        invalid.push_str(&declaration(i, super::caller_type(i)));
    }
    super::fs::write(root.join("Invalid.terls"), invalid + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    assert_eq!(
        errors.matches(cause).count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn traversal_cannot_borrow_a_different_parameters_bound() {
    reject_traversals(
        |i, ty| {
            format!("bad{i}[C: Iterable[{ty}], J](_items: C, other: J): List[Bool] -> [true | _v <- other].\n")
        },
        "list comprehension source must be List or Iterable",
    );
}

#[test]
fn traversal_requires_unique_item_evidence() {
    reject_traversals(
        |i, ty| {
            format!("bad{i}[C: Iterable[{ty}] + Iterable[List[{ty}]]](items: C): List[Bool] -> [true | _v <- items].\n")
        },
        "ambiguous trait receiver method `iterator`",
    );
}

#[test]
fn traversal_requires_narrowing_an_open_source_before_iteration() {
    reject_traversals(
        |i, ty| {
            let open = if i % 2 == 0 { "Term" } else { "Dynamic" };
            format!("bad{i}(source: {open}, value: {ty}): List[{ty}] -> [value | _v <- source].\n")
        },
        "list comprehension source must be List or Iterable",
    );
}

fn basket(import: &str, contract: &str, read: &str) {
    let source = format!(
        r#"import std.collections.{{{import}, Iterator}}.
pub struct Basket[T] {{ contents: List[T] }}.
pub impl {contract}[T] for Basket[T] {{
    (basket: Basket[T]) iterator(): Iterator[T] -> basket.contents.iterator().
}}.
{read}
"#
    );
    run_domains(&source, |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let output = read(Basket {{contents: [chosen, b]}});
    Domains.items{i}(output) and output == [chosen, b]"#
        )
    });
}

#[test]
fn traversal_uses_the_declared_iterator_for_user_collections() {
    basket(
        "Iterable",
        "Iterable",
        "read[T](items: Basket[T]): List[T] -> [v | v <- items].",
    );
}

#[test]
fn traversal_selects_a_user_iterator_through_a_bound() {
    basket(
        "Iterable",
        "Iterable",
        "read[C: Iterable[T], T](items: C): List[T] -> [v | v <- items].",
    );
}

#[test]
fn traversal_resolves_a_renamed_iterable_bound() {
    basket(
        "Iterable as Each",
        "Each",
        "read[C: Each[T], T](items: C): List[T] -> [v | v <- items].",
    );
}

#[test]
fn traversal_recognizes_a_renamed_standard_provider() {
    run_domains("import std.collections.{Iterable as Each, Set}.\n", |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let output = [v | v <- Set(chosen)];
    Domains.items{i}(output) and output == [chosen]"#
        )
    });
}

fn lifted_guard(contract: &str, parameter: &str, decision: &str, argument: &str) {
    let source = format!(
        r#"import std.core.{{Effect, {contract}}}.
import std.vm.Process.
select[T](items: List[T], keep: {parameter}): Effect[List[T]] ->
    [v | v <- items, {decision}].
"#
    );
    run_domains(&source, |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let plan = select([chosen], {argument});
    let _parked = Process.yield_now();
    let result = plan.run();
    Domains.items{i}(result) and result == (if {{flag -> [chosen]; _ -> []}})"#
        )
    });
}

#[test]
fn lifted_guard_uses_the_checked_stored_plan() {
    lifted_guard(
        "GuardResult",
        "Effect[Bool]",
        "keep",
        "Effect.succeed(flag)",
    );
}

#[test]
fn lifted_guard_uses_the_checked_callback_return() {
    lifted_guard(
        "GuardResult",
        "(T) -> Effect[Bool]",
        "keep(v)",
        "(_v) -> Effect.succeed(flag)",
    );
}

#[test]
fn lifted_guard_uses_the_checked_conditional_result() {
    lifted_guard(
        "GuardResult",
        "Bool",
        "if {keep -> Effect.succeed(true); _ -> Effect.succeed(false)}",
        "flag",
    );
}

#[test]
fn lifted_guard_uses_a_renamed_guard_contract() {
    lifted_guard(
        "GuardResult as Choice",
        "Bool",
        "Effect.succeed(keep)",
        "flag",
    );
}

#[test]
fn lifted_guard_short_circuits_a_stored_failure() {
    lifted_guard(
        "GuardResult",
        "Bool",
        "Effect.succeed(keep), if {keep -> Effect.succeed(true); _ -> Effect.fail(\"skipped\")}",
        "flag",
    );
}

#[test]
fn lifted_guard_cannot_narrow_a_declared_parameter_to_bool() {
    reject_traversals(
        |i, ty| {
            format!("bad{i}[R](items: List[{ty}], plan: Effect[R]): Effect[List[{ty}]] -> [v | v <- items, plan].\n")
        },
        "does not implement GuardResult",
    );
}

fn completed_filter(parameter: &str, decision: &str, argument: &str) {
    run_domains(
        &format!(
            r#"import std.core.GuardResult.
import std.vm.Process.
select[T](items: List[T], keep: {parameter}): List[T] ->
    [v | v <- items, {decision}].
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let plan = {argument};
    let _parked = Process.yield_now();
    let result = select([chosen], plan);
    Domains.items{i}(result) and result == (if {{flag -> [chosen]; _ -> []}})"#
            )
        },
    );
}

#[test]
fn completed_filter_reads_a_stored_decision() {
    completed_filter(
        "GuardResult.Completed",
        "keep",
        "GuardResult.from_bool(flag)",
    );
}

#[test]
fn completed_filter_reads_a_conditional_decision() {
    completed_filter(
        "Bool",
        "if {keep -> GuardResult.accept(); _ -> GuardResult.reject()}",
        "flag",
    );
}

#[test]
fn completed_filter_reads_a_direct_decision() {
    completed_filter("Bool", "GuardResult.from_bool(keep)", "flag");
}

#[test]
fn completed_filter_keeps_user_predicates_named_like_guard_helpers() {
    run_domains(
        r#"import std.core.GuardResult.
from_bool(keep: Bool): Bool -> not keep.
select[T](items: List[T], keep: Bool): List[T] ->
    [v | v <- items, from_bool(keep)].
"#,
        |i| {
            format!(
                r#"let result = select([a], flag);
    Domains.items{i}(result) and result == (if {{flag -> []; _ -> [a]}})"#
            )
        },
    );
}

#[test]
fn completed_filter_combines_stored_decisions_with_both() {
    completed_filter(
        "GuardResult.Completed",
        "keep.both(GuardResult.accept())",
        "GuardResult.from_bool(flag)",
    );
}

#[test]
fn completed_filter_combines_stored_decisions_with_either() {
    completed_filter(
        "GuardResult.Completed",
        "GuardResult.reject().either(keep)",
        "GuardResult.from_bool(flag)",
    );
}

#[test]
fn traversal_filters_payloads_by_ascending_and_descending_ranges() {
    run_domains(
        r#"take[T](first: T, second: T): List[T] ->
    [payload | {index, payload} <- [{0, first}, {1, second}, {2, first}, {3, second}],
        index in 1 .. 3, index in 2 .. 0].
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let output = take(chosen, b);
    Domains.items{i}(output) and output == [b, chosen]"#
            )
        },
    );
}

#[test]
fn catch_status_captured_by_effect_callbacks_preserves_value_domains() {
    observe(
        r#"import std.core.Effect.
recover[T](divisor: Int, expected: T, other: T): T ->
    try 84 div divisor {
        _ -> expected
    catch
        code -> Effect.succeed(other).map((fallback) -> if {code > 0 -> expected; _ -> fallback}).run()
    }.
"#,
        "recover(if {flag -> 0; _ -> 2}, chosen, b)",
    );
}

#[test]
fn deferred_yield_inside_a_lambda_runs_only_when_invoked() {
    observe(
        r#"import std.vm.Process.
defer[T](x: T): (() -> T) -> () -> let _p = Process.yield_now(); x.
select[T](flag: Bool, value: T, load: () -> T): T ->
    if {flag -> value; _ -> load()}.
"#,
        "select(flag, a, defer(b))",
    );
}

#[test]
fn deferred_calls_forward_suspension_across_multiple_callers() {
    observe(
        r#"import std.vm.Process.
first[T](x: T): T -> middle(x).
middle[T](x: T): T -> last(x).
last[T](x: T): T -> let _parked = Process.yield_now(); x.
other[T](x: T): T -> middle(x).
"#,
        "if {flag -> first(a); _ -> other(b)}",
    );
}

#[test]
fn tail_call_diamond_resumes_with_the_selected_value_domain() {
    observe(
        r#"import std.vm.Process.
choose[T](flag: Bool, a: T, b: T): T -> if {flag -> take_left(a); _ -> take_right(b)}.
take_left[T](x: T): T -> join(x).
take_right[T](x: T): T -> join(x).
join[T](x: T): T -> park(x).
park[T](x: T): T -> let _parked = Process.yield_now(); x.
"#,
        "choose(flag, a, b)",
    );
}

#[test]
fn flat_suspending_bindings_do_not_grow_the_compiler_stack() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut program = String::from("import std.core.Unit.\nvalid(n: Int): Bool -> n >= 0.\n");
    for i in 0..768 {
        program.push_str(&format!("assert(valid({i}));\n"));
    }
    program.push_str("Unit.\n");
    let path = root.join("Long.terls");
    std::fs::write(&path, &program).unwrap();
    super::run(root, &["run", "Long.terls"], true);
    // The last assertion must execute even though its success value is unused.
    std::fs::write(&path, program.replace("valid(767)", "valid(-1)")).unwrap();
    let failure = super::run(root, &["run", "Long.terls"], false);
    assert!(failure.contains("assertion failed"), "{failure}");
}

#[test]
fn suspending_join_chain_preserves_each_lexical_result_domain() {
    observe(
        r#"import std.vm.Process.
select[T](flag: Bool, left: T, right: T): T ->
    let first = if {flag -> let _pause = Process.yield_now(); left; _ -> right};
    let saved = first;
    let second = if {flag -> right; _ -> let _pause = Process.yield_now(); left};
    let third = if {flag -> let _pause = Process.yield_now(); saved; _ -> second};
    if {flag -> third; _ -> saved}.
"#,
        "select(flag, a, b)",
    );
}

#[test]
fn alternating_join_and_yield_bindings_preserve_the_full_chain() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut program = String::from("import std.core.Unit.\nimport std.vm.Process.\nlet x0 = 0;\n");
    for i in 0..384 {
        program.push_str(&format!(
            "let x{} = if {{ x{i} >= 0 -> let _p = Process.yield_now(); x{i} + 1; _ -> x{i} }};\nlet _q{i} = Process.yield_now();\n",
            i + 1
        ));
    }
    program.push_str("assert(x384 == 384);\nUnit.\n");
    std::fs::write(root.join("Mixed.terls"), program).unwrap();
    super::run(root, &["run", "Mixed.terls"], true);
}

#[test]
fn flat_suspending_calls_bind_each_completion_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut program = String::from(
        "import std.core.Unit.\nimport std.vm.Process.\npark(n: Int): Int -> let _y = Process.yield_now(); n + 1.\nlet x0 = 0;\n",
    );
    for i in 0..768 {
        program.push_str(&format!("let x{} = park(x{i});\n", i + 1));
    }
    program.push_str("assert(x768 == 768);\nUnit.\n");
    std::fs::write(root.join("Calls.terls"), program).unwrap();
    super::run(root, &["run", "Calls.terls"], true);
}

#[test]
fn suspending_join_chain_retains_typed_helper_results_through_yields() {
    observe(
        r#"import std.vm.Process.
park[T](value: T): T -> let _y = Process.yield_now(); value.
relay[T](flag: Bool, left: T, right: T): T ->
    let saved = park(left);
    let other = park(right);
    let _pause = Process.yield_now();
    let chosen = if {flag -> let _wait = Process.yield_now(); saved; _ -> other};
    let result = park(chosen);
    result.
"#,
        "relay(flag, a, b)",
    );
}

#[test]
fn flat_suspending_expressions_complete_their_enclosing_operation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut program = String::from(
        "import std.core.Unit.\nimport std.vm.Process.\npark(n: Int): Int -> let _y = Process.yield_now(); n + 1.\nadd(a: Int, b: Int): Int -> a + b.\nlet x0 = 0;\n",
    );
    let mut expected = 0;
    for i in 0..768 {
        let (value, step) = match i % 6 {
            0 => (format!("park(x{i}) + 1"), 2),
            1 => (format!("add(x{i} - {expected}, park(x{i}))"), 1),
            2 => (format!("add(park(x{i}), park(0))"), 2),
            3 => (format!("if {{park(x{i}) > 0 -> x{i} + 1; _ -> 0}}"), 1),
            4 => (
                format!("if {{x{i} >= 0 and park(x{i}) > 0 -> x{i} + 1; _ -> 0}}"),
                1,
            ),
            _ => (format!("park(park(x{i}))"), 2),
        };
        expected += step;
        program.push_str(&format!("let x{} = {value};\n", i + 1));
    }
    program.push_str(&format!("assert(x768 == {expected});\nUnit.\n"));
    std::fs::write(root.join("Expressions.terls"), program).unwrap();
    super::run(root, &["run", "Expressions.terls"], true);
}

#[test]
fn suspending_join_chain_preserves_nested_argument_domains() {
    observe(
        r#"import std.vm.Process.
park[T](value: T): T -> let _y = Process.yield_now(); value.
choose[T](flag: Bool, left: T, right: T): T -> if {flag -> left; _ -> right}.
relay[T](flag: Bool, left: T, right: T): T ->
    let first = park(park(left));
    let second = choose(flag, first, park(right));
    let both = choose(flag, park(first), park(second));
    let result = if {park(flag) -> first; _ -> both};
    result.
"#,
        "relay(flag, a, b)",
    );
}

#[test]
fn local_factory_aliases_preserve_each_branch_after_suspension() {
    run_domains(
        r#"import std.vm.Process.
pause[T](x: T): T -> let _p = Process.yield_now(); x.
first[T](v: T): ((T) -> {Bool, T}) -> (_item: T) -> {true, pause(v)}.
second[T](v: T): ((T) -> {Bool, T}) -> (_item: T) -> {false, v}.
choose[T](flag: Bool, a: T, b: T): {Bool, T} ->
    let cb = if {flag -> first(a); _ -> second(b)};
    let saved = cb;
    saved(b).
"#,
        |i| {
            format!(
                r#"let {{tag, answer}} = choose(flag, a, b);
    tag == flag and Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

/// One changed lifted callback must not invalidate every independent caller.
#[test]
fn local_factory_aliases_reuse_unrelated_suspended_callers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.Unit.
import std.io.Console.{println}.
import std.vm.Process.
pause[T](x: T): T -> let _p = Process.yield_now(); x.
"#,
    );
    let mut calls = String::new();
    let count = super::DOMAINS.len();
    for i in 0..count {
        source.push_str(&format!(
            r#"keep{i}[T](v: T): ((T) -> {{Bool, T}}) -> (item: T) -> {{true, pause(v)}}.
use{i}(): Unit ->
    let a = Domains.left{i}();
    let b = Domains.right{i}();
    let saved = keep{i}(a);
    let cb = saved;
    let {{captured, answer}} = cb(b);
    assert(Domains.scalar{i}(answer));
    assert(answer == (if {{captured -> a; _ -> b}}));
    println(if {{captured -> "capture"; _ -> "argument"}}).
"#
        ));
        calls.push_str(&format!("use{i}();\n"));
    }
    source.push_str(&calls);
    source.push_str("Unit.\n");
    for edited in [false, true] {
        if edited {
            source = source.replacen("{true, pause(v)}", "{false, pause(item)}", 1);
        }
        super::fs::write(root.join("Local.terls"), &source).unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(root)
            .args(["--timings", "--cache-dir", "cache", "run", "Local.terls"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{log}");
        let mut expected = vec!["capture"; count];
        if edited {
            expected[0] = "argument";
        }
        let actual = String::from_utf8(output.stdout).unwrap();
        assert_eq!(actual.lines().collect::<Vec<_>>(), expected);
        if edited {
            let stats = log
                .lines()
                .find(|line| line.contains("ir-reuse:"))
                .unwrap_or_else(|| panic!("{log}"));
            let lowered = stats
                .split_whitespace()
                .find_map(|part| part.strip_prefix("lowered="))
                .unwrap()
                .parse::<usize>()
                .unwrap();
            assert!(lowered < count, "{stats}");
        }
    }
}

/// Sibling closures can resume from different points in the same function.
#[test]
fn sibling_continuations_keep_distinct_signatures_and_captures() {
    run_domains(
        r#"import std.vm.Process.
park[T](value: T): T -> let _p = Process.yield_now(); value.
choose[T](flag: Bool, a: T, b: T): {T, T} ->
    let pick = ((use_left: Bool) -> park(if {use_left -> a; _ -> b}));
    let pair = ((value: T) -> {park(value), park(b)});
    let first = pick(flag);
    let {saved, right} = pair(first);
    let last = pick(not flag);
    if {flag -> {saved, right}; _ -> {saved, last}}.
"#,
        |i| {
            format!(
                r#"let {{first, other}} = choose(flag, a, b);
    Domains.scalar{i}(first) and Domains.scalar{i}(other)
        and first == (if {{flag -> a; _ -> b}})
        and other == (if {{flag -> b; _ -> a}})"#
            )
        },
    );
}

fn scoped_completed_effect(expression: &str) {
    run_domains("import std.core.Effect.\n", |i| {
        format!(
            r#"let first = if {{flag -> a; _ -> b}};
    let other = if {{flag -> b; _ -> a}};
    let plan = Effect.succeed(first);
    let nested = Effect.succeed(other);
    let result = {expression};
    let original = plan.run();
    Domains.scalar{i}(result) and result == other
        and Domains.scalar{i}(original) and original == first"#
        )
    });
}

#[test]
fn completed_effect_case_patterns_shadow_outer_plans() {
    scoped_completed_effect(
        "case {flag, nested} {{true, plan} -> plan.run(); {false, plan} -> plan.run()}",
    );
}

#[test]
fn completed_effect_protected_patterns_shadow_outer_plans() {
    scoped_completed_effect("try nested {plan -> plan.run() catch _ -> first}");
}

#[test]
fn completed_effect_lambda_parameters_shadow_outer_plans() {
    scoped_completed_effect("let run = ((plan) -> plan.run()); run(nested)");
}

#[test]
fn completed_effect_comprehensions_survive_binding_continuations() {
    run_domains("import std.core.Effect.\n", |i| {
        let checks =
            format!("when {{true <- Domains.scalar{i}(a)}} else {{_ -> false}};\n    ").repeat(19);
        format!(
            r#"{checks}let chosen = if {{flag -> a; _ -> b}};
    let values = [Effect.succeed(item).run() | item <- [chosen, a]];
    Domains.items{i}(values) and values == [chosen, a]"#
        )
    });
}

#[test]
fn traversal_uses_a_user_range_iterator_for_each_payload_type() {
    run_domains(
        r#"import std.collections.{Iterable, Iterator}.
pub struct Range[T] { contents: List[T] }.
pub impl Iterable[T] for Range[T] {
    (range: Range[T]) iterator(): Iterator[T] -> range.contents.iterator().
}.
read[T](source: Range[T]): List[T] -> [v | v <- source].
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let output = read(Range {{contents: [chosen, a]}});
    Domains.items{i}(output) and output == [chosen, a]"#
            )
        },
    );
}
