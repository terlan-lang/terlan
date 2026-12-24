//! Later exact arguments cannot compensate for a missing first argument type.
use super::{run_with_modules, DOMAINS};

fn check(binding: &str) {
    let mut provider = String::from(
        r#"import provider.Domains.{Row, Other, Ticket, Signal}.
import std.vm.{Bytes, BitString}.
import std.core.{Option, Result, Unit}.
module provider.Choice.
"#,
    );
    for (i, (ty, other, _, _)) in DOMAINS.into_iter().enumerate() {
        let good = format!("pub pick{i}(x: {ty}, a: Term, b: Term): Bool -> true.\n");
        let bad = format!("pub pick{i}(x: {other}, a: Int, b: Int): Bool -> false.\n");
        if i % 2 == 0 {
            provider.push_str(&good);
            provider.push_str(&bad);
        } else {
            provider.push_str(&bad);
            provider.push_str(&good);
        }
    }
    run_with_modules(
        &[("Choice", &provider)],
        r#"import provider.Choice.
import std.vm.Process.
keep[T](x: T): T -> x.
invoke[T](f: () -> T): T -> f().
"#,
        |i| {
            let binding = binding.replace('#', &i.to_string());
            format!("let chosen = if {{flag -> a; _ -> b}};\n    {binding};\n    assert(chosen == answer);\n    Choice.pick{i}(answer, 1, 2)")
        },
    );
}

#[test]
fn direct_overload_result_is_preserved() {
    check("let answer = chosen");
}

#[test]
fn callback_aliases_preserve_overload_choice() {
    check("let f = Domains.left#; let g = Domains.right#; let answer = if {flag -> f(); _ -> g()}");
}

#[test]
fn generic_callback_results_preserve_overload_choice() {
    check("let answer = if {flag -> invoke(Domains.left#); _ -> invoke(Domains.right#)}");
}

#[test]
fn callback_field_preserves_overload_choice() {
    check("let pair = {first: Domains.left#, second: Domains.right#}; let answer = if {flag -> (pair.first)(); _ -> (pair.second)()}");
}

#[test]
fn computed_callback_preserves_overload_choice() {
    check("let f = if {flag -> Domains.left#; _ -> Domains.right#}; let answer = f()");
}

#[test]
fn suspended_callback_preserves_overload_choice() {
    check("let f = if {flag -> Domains.left#; _ -> Domains.right#}; let _pause = Process.yield_now(); let answer = invoke(f)");
}

fn phantom(binding: &str) {
    let mut provider = String::from(
        r#"import provider.Domains.{Row, Other, Ticket, Signal}.
import std.vm.{Bytes, BitString}.
import std.core.{Option, Result, Unit}.
module provider.Choice.
pub opaque type Mark[T] = Int.
"#,
    );
    for (i, (ty, other, _, _)) in DOMAINS.into_iter().enumerate() {
        provider.push_str(&format!(
            r#"
pub left{i}(): Mark[{ty}] -> Mark[{ty}](11).
pub right{i}(): Mark[{ty}] -> Mark[{ty}](23).
pub pick{i}(x: Mark[{ty}], a: Term, b: Term): Bool -> true.
pub pick{i}(x: Mark[{other}], a: Int, b: Int): Bool -> false.
"#
        ));
    }
    run_with_modules(&[("Choice", &provider)], "import provider.Choice.\n", |i| {
        let binding = binding.replace('#', &i.to_string());
        format!("{binding};\n    Choice.pick{i}(answer, 1, 2)")
    });
}

#[test]
fn phantom_argument_direct_control() {
    phantom("let answer = if {flag -> Choice.left#(); _ -> Choice.right#()}");
}

#[test]
fn phantom_argument_aliases_cannot_select_an_unrelated_body() {
    phantom("let f = Choice.left#; let g = Choice.right#; let answer = if {flag -> f(); _ -> g()}");
}

#[test]
fn phantom_argument_after_a_callback_branch() {
    phantom("let f = if {flag -> Choice.left#; _ -> Choice.right#}; let answer = f()");
}

#[test]
fn local_reference_branches_keep_their_declared_signature() {
    super::run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
"#,
        |i| {
            let ty = super::caller_type(i);
            format!(
                r#"let f = if {{flag -> first{i}; _ -> second{i}}};
    let answer = f();
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}}).
first{i}(): {ty} -> Domains.left{i}().
second{i}(): {ty} -> Domains.right{i}()"#
            )
        },
    );
}

#[test]
fn local_reference_product_retains_distinct_targets() {
    super::run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
"#,
        |i| {
            let ty = super::caller_type(i);
            format!(
                r#"let pair = {{first{i}, second{i}}};
    let {{left, right}} = pair;
    let answer = if {{flag -> left(); _ -> right()}};
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}}).
first{i}(): {ty} -> Domains.left{i}().
second{i}(): {ty} -> Domains.right{i}()"#
            )
        },
    );
}

fn stored(setup: &str, expression: &str) {
    super::run_domains(
        "import std.core.Option.{Some}.\nimport std.collections.Map.\nimport std.vm.Process.\n",
        |i| {
            let setup = setup.replace('#', &i.to_string());
            let expression = expression.replace('#', &i.to_string());
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    {setup};
    case {expression} {{
        Some(callback) ->
            let result = callback();
            Domains.scalar{i}(result) and result == chosen;
        _ -> false
    }}"#
            )
        },
    );
}

#[test]
fn list_first_preserves_named_callback() {
    stored(
        "let callbacks = if {flag -> [Domains.left#]; _ -> [Domains.right#]}",
        "callbacks.first()",
    );
}

#[test]
fn map_lookup_preserves_named_callback() {
    stored(
        "let callbacks = Map({true, Domains.left#}, {false, Domains.right#})",
        "callbacks.get(flag)",
    );
}

#[test]
fn option_retains_the_selected_callback() {
    stored(
        "let callback = if {flag -> Domains.left#; _ -> Domains.right#}",
        "Some(callback)",
    );
}

#[test]
fn suspended_option_preserves_callback_identity() {
    stored("let selected = if {flag -> Some(Domains.left#); _ -> Some(Domains.right#)}; let _pause = Process.yield_now()", "selected");
}

#[test]
fn list_pattern_preserves_two_callable_slots() {
    check("let callbacks = [Domains.left#, Domains.right#]; let answer = case callbacks { [left, right] -> if {flag -> left(); _ -> right()}; _ -> chosen }");
}

#[test]
fn same_named_local_wins_inside_a_callback_product() {
    super::run_domains("", |i| {
        format!(
            r#"let other{i} = Domains.left{i};
    let pair = {{other{i}, Domains.right{i}}};
    let {{first, second}} = pair;
    let answer = if {{flag -> first(); _ -> second()}};
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}}).
other{i}(): String -> "hidden""#
        )
    });
}

#[test]
fn user_list_and_standard_list_use_distinct_overloads() {
    run_with_modules(
        &[(
            "Boxes",
            r#"module provider.Boxes.
pub struct List[T] { item: T }.
pub wrap[T](value: T): provider.Boxes.List[T] -> List {item: value}.
"#,
        )],
        r#"import provider.Boxes.
import std.vm.{Bytes, BitString}.
import std.core.{Option, Result}.
"#,
        |i| {
            let ty = super::caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let wrapped = Boxes.wrap(chosen);
    tagged{i}(wrapped) and not tagged{i}([chosen]) and wrapped.item == chosen.
tagged{i}(items: List[{ty}]): Bool -> false.
tagged{i}(items: Boxes.List[{ty}]): Bool -> true"#
            )
        },
    );
}

#[test]
fn same_layout_constructor_calls_keep_the_receiver_owner() {
    super::run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.{Option, Result}.
"#,
        |i| {
            let ty = super::caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let left = Left{i}(payload = chosen);
    let right = Right{i}(payload = chosen);
    left.first_owner() and not right.first_owner()
        and left.payload == chosen and right.payload == chosen.
struct Left{i} {{ payload: {ty} }}.
struct Right{i} {{ payload: {ty} }}.
(item: Left{i}) first_owner(): Bool -> true.
(item: Right{i}) first_owner(): Bool -> false"#
            )
        },
    );
}

fn callable_field_chain(binding: &str) {
    super::run_domains(
        r#"import std.vm.Process.
struct Link[T] { step: () -> T }.
wrap[T](x: T): Link[T] -> Link {step: () -> x}.
pause[T](x: T): T -> let _p = Process.yield_now(); x.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let answer = {binding};
    Domains.scalar{i}(answer) and answer == chosen"#
            )
        },
    );
}

#[test]
fn callable_field_chain_preserves_nested_receiver_types() {
    callable_field_chain("wrap(wrap(wrap(chosen))).step().step().step()");
}

#[test]
fn callable_field_chain_preserves_receiver_after_suspension() {
    callable_field_chain("pause(wrap(wrap(chosen))).step().step()");
}

#[test]
fn callable_field_chain_keeps_branch_selection() {
    callable_field_chain("(if {flag -> wrap(wrap(a)); _ -> wrap(wrap(b))}).step().step()");
}

#[test]
fn receiver_chain_keeps_pure_method_and_argument_bindings() {
    super::run_domains(
        r#"struct Step[T] { item: T }.
@pure
(value: Step[T]) forward[T](flag: Bool, other: Step[T]): Step[T] -> if {flag -> value; _ -> other}.
@pure
(value: Step[T]) read[T](): T -> value.item.
@pure
follow[T](base: Step[T], other: Step[T], flag: Bool): T ->
    base.forward(flag, other).forward(true, base).read().
"#,
        |i| {
            format!("let chosen = if {{flag -> a; _ -> b}}; let result = follow(Step {{item: a}}, Step {{item: b}}, flag); Domains.scalar{i}(result) and result == chosen")
        },
    );
}

#[test]
fn receiver_chain_rejects_an_unproven_inner_callback() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut invalid = String::from(
        r#"import provider.Domains.
import std.core.Unit.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
import std.vm.{Bytes, BitString}.
struct Step[T] { next: () -> T }.
struct Value[T] { item: T }.
@pure
(value: Value[T]) read[T](): T -> value.item.
"#,
    );
    for i in 0..DOMAINS.len() {
        let ty = super::caller_type(i);
        invalid.push_str(&format!(
            "@pure\nreject{i}(item: Step[Value[{ty}]]): {ty} -> item.next().read().\n"
        ));
    }
    super::fs::write(root.join("Invalid.terls"), invalid + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    assert_eq!(
        errors.matches("annotated @pure must be pure").count(),
        DOMAINS.len(),
        "{errors}"
    );
}
