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
