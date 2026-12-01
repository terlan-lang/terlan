//! Source constructor bodies must execute, not merely select a field layout.

use super::native_object_test_support::{
    assert_managed_native_object_invocations, NativeObjectInvocation,
};
use super::{emit_native_application_object, status, NativeModule};
use crate::terlan_hir::{
    checked_in_std_interfaces_for_module, resolve_syntax_module_output_with_interfaces,
    syntax_module_output_to_interface,
};
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::{lower_syntax_module_output_to_core, type_check_syntax_module_output};

/// Mutates one numeric token regardless of formatter grouping, failing on drift.
pub(super) fn replace_integer_literal(source: &str, original: i64, replacement: i64) -> String {
    use crate::terlan_syntax::integer_literals::{format_integer, parse_integer};
    let tokens = crate::terlan_syntax::lexer::lex(source).expect("lex provider fixture");
    let matches = tokens
        .iter()
        .filter(|token| {
            token.kind == crate::terlan_syntax::TokenKind::Int
                && parse_integer(&token.text) == Some(original)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        matches.len(),
        1,
        "fixture must contain one integer {original}"
    );
    let token = matches[0];
    format!(
        "{}{}{}",
        &source[..token.start],
        format_integer(replacement),
        &source[token.end..]
    )
}

#[test]
fn integer_fixture_mutations_preserve_strings_comments_and_grouping() {
    for literal in ["16384", "16_384", "0x40_00"] {
        let source = format!("module mutation. // 16_384\npub value(): Int -> {literal}.\npub label(): String -> \"16_384\".\n");
        let changed = replace_integer_literal(&source, 16384, 17);
        assert!(changed.contains("value(): Int -> 17."));
        assert!(changed.contains("// 16_384"));
        assert!(changed.contains("\"16_384\""));
    }
}

#[test]
#[should_panic(expected = "fixture must contain one integer")]
fn missing_integer_fixture_mutations_fail_before_running_the_provider() {
    replace_integer_literal("module mutation. pub value(): Int -> 1.", 16384, 17);
}

#[test]
fn completed_guard_values_do_not_admit_unreachable_effect_adapters() {
    check_sources(&[
        r#"
module completed_guard_values.
import std.core.GuardResult.{accept, reject, value}.
pub check(): Bool ->
    value(accept()) and not value(reject()).
"#,
        include_str!("../../../../../std/core/GuardResult.terl"),
        include_str!("../../../../../std/core/Effect.terl"),
    ]);
}

#[test]
fn empty_byte_operands_adapt_without_losing_suspending_producers() {
    check_sources(&[r#"
module empty_byte_operands.
import std.vm.{Bytes, Process}.
pub produce(): List[Never] -> let _parked = Process.yield_now(); [].
pub check(): Bool ->
    let values = [];
    Bytes.from_list([]).length() == 0
        and Bytes.from_list(values).length() == 0
        and Bytes.from_list(produce()).length() == 0
        and Bytes.from_list([42]).length() == 1.
"#]);
}

#[test]
fn unconstrained_empty_maps_retain_uninhabited_slots() {
    check_sources(&[
        r#"
module empty_map_bottom.
import std.collections.Map.
pub check(): Bool ->
    let values = Map();
    let alias = values;
    alias.is_empty() and values.size() == 0.
"#,
        include_str!("../../../../../std/collections/Map.terl"),
    ]);
}

#[test]
fn empty_map_observation_preserves_later_mutation() {
    check_sources(&[
        r#"
module empty_map_mutation.
import std.collections.Map.
pub check(): Bool ->
    let values = Map();
    let before = values.is_empty();
    values.put("first", 42);
    before and values.size() == 1 and values.contains_key("first").
"#,
        include_str!("../../../../../std/collections/Map.terl"),
    ]);
}

#[test]
fn later_callable_argument_completes_result_variant_inference() {
    check_sources(&[r#"
module result_callable_inference.
import std.core.Result.{Err, Ok, Result}.

shrink_result[T, E](
    value: Result[T, E],
    shrink_ok: (T) -> List[T],
    shrink_err: (E) -> List[E],
): List[Result[T, E]] ->
    case value {
        Ok(ok_value) -> case shrink_ok(ok_value) {
            [value | _] -> [Ok(value)];
            [] -> []
        };
        Err(err_value) -> case shrink_err(err_value) {
            [value | _] -> [Err(value)];
            [] -> []
        }
    }.

shrink_int(_value: Int): List[Int] -> [0].
shrink_string(_value: String): List[String] -> [""].

pub check(): Bool ->
    case shrink_result(Err("bad"), shrink_int, shrink_string) {
        [Err(value)] -> value == "";
        _ -> false
    }.
"#]);
}

#[test]
fn qualified_option_payload_retains_managed_receiver_type() {
    let source = r#"
module qualified_option_payload.
import std.core.Option.{Some, None}.
import std.vm.Bytes.
make(): std.core.Option.Option[std.vm.Bytes.Bytes] -> Some(Bytes.from_list([1, 2])).
pub check(): Bool -> case make() { Some(value) -> value.length() == 2; None -> false }.
"#;
    check_sources(&[source]);
    check_sources(&[source, include_str!("../../../../../std/core/Option.terl")]);
}

#[test]
fn exhaustive_receiver_option_case_composes_after_suspension() {
    check_sources(&[
        r#"
module suspending_receiver_option_case.
import app.Model.{count, current, current_state, make, value}.
import std.core.Option.{None, Some}.
import type std.core.Option.{Option}.
import type app.Model.{Transition}.
import std.vm.Process.
load(): Option[Transition] ->
    let _parked = Process.yield_now();
    Some(make()).
pub check(): Bool ->
    when {
        Some(opened) <- load();
        Some(partial) <- load();
        Some(closed) <- load()
    } else {
        _ -> false
    };
    opened.current_state().count() == 1
        and case opened.current_state().current() {
            None -> false;
            Some(payload) -> payload.value() == 42
        }
        and partial.current_state().count() == 1
        and closed.current_state().count() == 1.
"#,
        r#"
module app.Model.
import std.core.Option.{Some}.
import type std.core.Option.{Option}.
pub struct Payload { value: Int }.
pub struct State { count: Int, current: Option[Payload] }.
pub struct Transition { state: State }.
pub (payload: Payload) value(): Int -> payload.value.
pub (state: State) count(): Int -> state.count.
pub (state: State) current(): Option[Payload] -> state.current.
pub (transition: Transition) current_state(): State -> transition.state.
pub make(): Transition ->
    Transition {state: State {count: 1, current: Some(Payload {value: 42})}}.
"#,
        include_str!("../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn typed_scalar_owner_defers_nested_case_to_control_lowering() {
    let case = crate::terlan_typeck::CoreExpr::Case {
        scrutinee: Box::new(crate::terlan_typeck::CoreExpr::Int(1)),
        clauses: vec![
            crate::terlan_typeck::CoreCaseClause {
                pattern: crate::terlan_typeck::CorePattern::Int(1),
                guard: None,
                body: crate::terlan_typeck::CoreExpr::Var("true".to_string()),
            },
            crate::terlan_typeck::CoreCaseClause {
                pattern: crate::terlan_typeck::CorePattern::Wildcard,
                guard: None,
                body: crate::terlan_typeck::CoreExpr::Var("false".to_string()),
            },
        ],
    };
    let owner = crate::terlan_typeck::CoreExpr::BinaryOp {
        operator: "and".to_string(),
        left: Box::new(crate::terlan_typeck::CoreExpr::Var("true".to_string())),
        right: Box::new(case),
    };
    let params = std::collections::HashMap::new();
    let param_types = std::collections::HashMap::new();
    let functions = std::collections::HashMap::new();
    let function_types = std::collections::HashMap::new();
    let constructors = super::constructors::NativeConstructorLayouts::new();
    let lowered = super::collection_values::try_lower_typed_value(
        &owner,
        &crate::terlan_typeck::CoreType::Bool,
        &params,
        &param_types,
        &functions,
        &function_types,
        &constructors,
    )
    .expect("defer nested case");
    assert!(lowered.is_none());
}

#[test]
fn imported_integer_union_arm_is_constant_after_suspension() {
    check_sources(&[
        r#"
module imported_integer_union_consumer.
import app.Direction.{FORWARD}.
import type app.Direction.{Direction}.
import std.vm.Process.
pub struct Completed { direction: Direction }.
pub (completed: Completed) direction(): Direction -> completed.direction.
load(): Completed ->
    let _parked = Process.yield_now();
    Completed {direction: FORWARD}.
pub check(): Bool ->
    let completed = load();
    completed.direction() == FORWARD.
"#,
        r#"
module app.Direction.
pub type Direction: Int = FORWARD = 1 | REVERSE = -1.
"#,
    ]);
}

#[test]
fn tuple_option_patterns_retain_scalar_payloads_in_boolean_bindings() {
    check_sources(&[
        r#"
module tuple_option_payload.
import std.collections.List.
import std.core.Option.{None, Some}.
pub check(): Bool ->
    let values = List(1, 2, 1, 3);
    let result = values.subtract(List(1, 3));
    case {result.first(), values.first()} {
        {None, _} -> false;
        {_, None} -> false;
        {Some(result_first), Some(source_first)} ->
            let result_is_expected = result.length() == 2 and result_first == 2;
            let source_is_unchanged = values.length() == 4 and source_first == 1;
            result_is_expected and source_is_unchanged
    }.
"#,
        include_str!("../../../../../std/core/Option.terl"),
        include_str!("../../../../../std/collections/List.terl"),
    ]);
}

#[test]
fn qualified_list_parameters_share_literal_and_rest_storage() {
    check_sources(&[
        r#"
module qualified_list_storage.
import std.collections.List.
import std.core.Option.{None, Some}.
tail_starts_with_two(values: std.collections.List.List[Int]): Bool ->
    case values.first() { Some(first) -> values.length() == 2 and first == 2; None -> false }.
nested(values: std.collections.List.List[std.collections.List.List[Int]]): Bool ->
    case values.first() { Some(first) -> tail_starts_with_two(first); None -> false }.
pub check(): Bool ->
    nested(List(List(2, 3))) and
    (case List(1, 2, 3).rest() { Some(tail) -> tail_starts_with_two(tail); None -> false }).
"#,
        include_str!("../../../../../std/core/Option.terl"),
        include_str!("../../../../../std/collections/List.terl"),
    ]);
}

#[test]
fn imported_record_alias_retains_declared_layout_identity() {
    check_sources(&[
        r#"
module record_alias.
import std.collections.List.
import app.Containers.{List as Renamed}.
import app.Other.{List as OtherList}.
pub check(): Bool ->
    let boxed = Renamed(value = 42);
    let other = OtherList(label = "safe");
    boxed.value == 42 and other.label == "safe" and List(1, 2).length() == 2.
"#,
        r#"
module app.Containers.
pub struct List { value: Int }.
"#,
        r#"
module app.Other.
pub struct List { label: String }.
"#,
        include_str!("../../../../../std/core/Option.terl"),
        include_str!("../../../../../std/collections/List.terl"),
    ]);
}

#[test]
fn unconstrained_empty_lists_retain_the_checked_bottom_type() {
    check_sources(&[r#"
module empty_list_bottom.
import std.collections.List.
import std.core.Option.{None, Some}.
pub type Box[T] = {Atom["box"], List[T]}.
pack[T](values: List[T]): Box[T] -> {Atom["box"], values}.
observe[T](values: List[T], _predicate: (T) -> Bool): Bool -> values.is_empty().
observe_box[T](_values: Box[T], _predicate: (T) -> Bool): Bool -> true.
choose[T](values: List[T], value: T): T ->
    case values.first() { Some(first) -> first; None -> value }.
pub check(): Bool ->
    let values = [];
    values.length() == 0
    and (case values.first() { None -> true; Some(_) -> false })
    and observe([], (value) -> value == value)
    and observe_box(pack([]), (value) -> value == value)
    and choose([], 42) == 42
    and choose([], "value") == "value".
"#]);
}

#[test]
fn empty_binding_adopts_its_generic_consumer_and_later_mutation() {
    check_sources(&[r#"
module empty_binding_context.
import std.collections.List.
import std.core.Option.{None, Some}.
choose[T](values: List[T], value: T): T ->
    case values.first() { Some(first) -> first; None -> value }.
pub check(): Bool ->
    let values = [];
    let mutating = [];
    let initial_size = mutating.length();
    mutating.push(42);
    choose(values, 42) == 42 and initial_size == 0 and mutating.length() == 1.
"#]);
}

#[test]
fn empty_list_values_retain_independent_consumer_layouts() {
    check_sources(&[r#"
module empty_bottom_reuse.
import std.collections.List.
import std.core.Option.{None, Some}.
choose[T](values: List[T], value: T): T ->
    case values.first() { Some(first) -> first; None -> value }.
pub returned(values: List[Never]): List[Int] -> values.
pub produced(): List[Never] -> [].
pub returned_expression(): List[String] -> produced().
pub check(): Bool ->
    let values = [];
    let created = List();
    let output = produced();
    choose(values, 42) == 42
    and choose(values, "value") == "value"
    and choose(created, 42) == 42
    and choose(output, 42) == 42
    and choose(output, "value") == "value"
    and choose(produced(), 42) == 42
    and returned(values).is_empty()
    and returned_expression().is_empty().
"#]);
}

#[test]
fn empty_list_read_before_mutation_keeps_its_original_type() {
    check_sources(&[r#"
module empty_reuse_flow.
import std.collections.List.
import std.core.Option.{None, Some}.
choose[T](values: List[T], value: T): T ->
    case values.first() { Some(first) -> first; None -> value }.
pub check(): Bool ->
    let values = [];
    let before = choose(values, "empty");
    values.push(42);
    before == "empty" and choose(values, 7) == 42.
"#]);
}

#[test]
fn nested_empty_literals_share_the_concrete_sibling_layout() {
    check_sources(&[r#"
module nested_empty_bottom.
import std.collections.List.
import std.core.Option.{None, Some}.
pub check(): Bool ->
    let values = [[], [42]];
    values[0].is_empty()
    and (case values[1].first() { Some(value) -> value == 42; None -> false }).
"#]);
}

#[test]
fn wrapped_named_callable_retains_signature_and_lexical_shadowing() {
    check_sources(&[
        r#"
module wrapped_named_callable.
import std.core.Option.{Option, Some, None}.
increment(value: Int): Int -> value + 1.
use[A, B](value: A, transform: (A) -> B): B -> transform(value).
wrapped[A, B](value: Option[(A) -> B], argument: A): Option[B] ->
    case value { Some(transform) -> Some(transform(argument)); None -> None }.
shadowed(increment: (String) -> Int): Int -> use("hello", increment).
pub check(): Bool -> (case wrapped(Some(increment), 41) { Some(result) -> result == 42; None -> false })
    and shadowed((value) -> value.byte_size()) == 5.
"#,
        include_str!("../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn generic_receiver_callback_does_not_select_an_ordinary_function() {
    check_sources(&[
        r#"
module receiver_callback.
import app.Methods.{Box}.
import app.Others.
pub check(): Bool ->
    let boxed = Box([1, 2]);
    let strings = Box(["value"]);
    boxed.visit((items) -> items.length()) == 2
    and strings.visit((items) -> items.length()) == 1
    and Others.visit(boxed, (_items) -> 0) == 99.
"#,
        r#"
module app.Methods.
pub struct Box[T] { values: List[T] }.
pub constructor Box[T] { (items: List[T]): Box[T] -> Box(values = items) }.
pub (boxed: Box[T]) visit(cb: (List[T]) -> Int): Int -> cb(boxed.values).
"#,
        r#"
module app.Others.
import app.Methods.{Box}.
pub visit[T](boxed: Box[T], cb: (List[T]) -> Int): Int -> 99.
"#,
    ]);
}

#[test]
fn generic_result_callback_equality_retains_variant_layout() {
    check_sources(&[
        r#"
module result_callback_equality.
import std.core.Result.{Result, Ok, Err}.
pub type Problem.
pub trait Mapper[F[_, _]] {
    map[A, B, E](value: F[A, E], transform: (A) -> B): F[B, E].
    map_error[A, E, G](value: F[A, E], transform: (E) -> G): F[A, G].
}.
pub impl Mapper[Result] for Result {
    map(value: Result[A, E], transform: (A) -> B): Result[B, E] ->
        case value { Ok(x) -> Ok(transform(x)); Err(reason) -> Err(reason) }.
    map_error(value: Result[A, E], transform: (E) -> G): Result[A, G] ->
        case value { Ok(x) -> Ok(x); Err(reason) -> Err(transform(reason)) }.
}.
increment(value: Int): Int -> value + 1.
error_text(_problem: Problem): String -> "problem".
pub check(): Bool -> Mapper.map(Ok(1), increment) == Ok(2)
    and Mapper.map(Ok(1), increment) != Ok(3)
    and Mapper.map_error(Err(Problem), error_text) == Err("problem")
    and Mapper.map_error(Err(Problem), error_text) != Err("different").
"#,
        include_str!("../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn checked_let_preserves_typed_result_failures_in_native_control_flow() {
    check_sources(&[
        r#"
module checked_result_failure.
import checked_result_failure.Failure.
import checked_result_failure.Model.{Parsed}.
import std.core.Result.{Err, Ok}.
import type checked_result_failure.Failure.{Failure}.
import type checked_result_failure.Model.{Parsed}.
import type std.core.Result.{Result}.
parse_one(value: Int): Result[Int, Failure] ->
    if { value < 0 -> Err(Failure.Missing); true -> Ok(value) }.
map_failure(reason: Int): Result[Int, Failure] ->
    case reason {
        0 -> if {
            reason == 0 -> Err(Failure.Missing);
            true -> Err(Failure.Invalid)
        };
        _ -> Ok(reason)
    }.
parse(values: List[Int]): Result[Parsed, Failure] ->
    case values {
        [first, second] -> when {
            Ok(left) <- parse_one(first);
            Ok(right) <- parse_one(second)
        } else {
            Err(reason) -> Err(reason);
            _ -> Err(Failure.Invalid)
        };
        Ok(Parsed(left + right));
        _ -> Err(Failure.Invalid)
    }.
pub check(): Bool ->
    parse([20, 22]) == Ok(Parsed(42))
        and parse([-1, 22]) == Err(Failure.Missing)
        and map_failure(0) == Err(Failure.Missing)
        and map_failure(7) == Ok(7).
"#,
        r#"
module checked_result_failure.Failure.
pub type Failure: Int = Missing = 5 | Invalid = 6.
"#,
        r#"
module checked_result_failure.Model.
pub struct Parsed { total: Int }.
pub constructor Parsed { (total: Int): Parsed -> Parsed {total: total} }.
"#,
        include_str!("../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn nested_result_binding_preserves_its_outer_error_identity() {
    check_sources(&[
        r#"
module nested_result_binding.
import nested_result_binding.Change.{Change}.
import nested_result_binding.Item.{Item}.
import std.collections.List.
import std.core.Option.{None, Some}.
import std.core.Result.{Err, Ok}.
import type nested_result_binding.Change.{Change, ChangeFailure}.
import type nested_result_binding.Item.{Item, ItemFailure}.
import type std.core.Option.{Option}.
import type std.core.Result.{Result}.
pub struct Book { items: List[Item], total: Int }.
pub type BookFailure: Int = ITEM_REJECTED = 3
    | CHANGE_REJECTED = 4
    | BOOK_REJECTED = 5.
find_item(items: List[Item]): Option[Item] -> case items {
    [] -> None;
    [item | remaining] -> if {
        item.value() == 42 -> Some(item);
        true -> find_item(remaining)
    }
}.
items_valid(items: List[Item]): Bool -> case items {
    [] -> true;
    [item | remaining] -> item.value() > 0 and items_valid(remaining)
}.
replace_item(items: List[Item], replacement: Option[Item]): List[Item] ->
    case items {
        [] -> case replacement {None -> []; Some(item) -> [item]};
        [_item | remaining] -> case replacement {
            None -> remaining;
            Some(item) -> [item | remaining]
        }
    }.
snapshot(items: List[Item], total: Int): Result[Book, BookFailure] -> if {
    items_valid(items) -> Ok(Book {items: items, total: total});
    true -> Err(BookFailure.BOOK_REJECTED)
}.
(book: Book) first(): Option[Item] -> book.items.first().
pub (book: Book) total_value(): Int -> book.total.
book_valid(book: Book): Bool -> items_valid(book.items).
apply(
    book: Book,
    adjustment: Int,
    request: Item,
    payload: Item,
): Result[Book, BookFailure] ->
    if {
        not book_valid(book) -> Err(BookFailure.BOOK_REJECTED);
        true -> let existing = find_item(book.items);
            let change = case existing {
                None -> case Item(42) {
                    Err(_reason) -> Err(BookFailure.ITEM_REJECTED);
                    Ok(created) -> case Change(Some(created), 0) {
                        Err(_reason) -> Err(BookFailure.CHANGE_REJECTED);
                        Ok(projected) -> Ok(projected)
                    }
                };
                Some(item) -> case Change(Some(item), 0) {
                    Err(_reason) -> Err(BookFailure.CHANGE_REJECTED);
                    Ok(projected) -> Ok(projected)
                }
            };
            case change {
                Err(reason) -> Err(reason);
                Ok(projected) ->
                    let remaining = projected.remaining();
                    let realized = projected.total_value();
                    snapshot(
                        replace_item(book.items, remaining),
                        book.total
                            + request.value()
                            + payload.value()
                            + realized
                            + adjustment,
                    )
            }
    }.
pub check(): Bool -> when {
    Ok(anchor) <- Item(42);
    Ok(book) <- apply(Book {items: [], total: 0}, 0, anchor, anchor);
    Some(item) <- book.first()
} else {
    _ -> false
};
book.total_value() == 84 and item.value() == 42.
"#,
        r#"
module nested_result_binding.Item.
import std.core.Result.{Ok}.
import type std.core.Result.{Result}.
pub type ItemFailure: Int = INVALID_ITEM = 1.
pub struct Item { value: Int }.
pub constructor Item {
    (value: Int): Result[Item, ItemFailure] -> Ok(Item {value: value})
}.
pub (item: Item) value(): Int -> item.value.
"#,
        r#"
module nested_result_binding.Change.
import std.core.Option.{None, Some}.
import std.core.Result.{Ok}.
import type nested_result_binding.Item.{Item}.
import type std.core.Option.{Option}.
import type std.core.Result.{Result}.
pub type ChangeFailure: Int = INVALID_CHANGE = 2.
pub struct Change { remaining_item: Option[Item], realized_value: Int }.
pub constructor Change {
    (remaining_item: Option[Item], realized_value: Int): Result[Change, ChangeFailure] ->
        case remaining_item {
            None -> Ok(Change {
                remaining_item: None,
                realized_value: realized_value,
            });
            Some(item) -> Ok(Change {
                remaining_item: Some(item),
                realized_value: realized_value,
            })
        }
}.
pub (change: Change) remaining(): Option[Item] -> change.remaining_item.
pub (change: Change) total_value(): Int -> change.realized_value.
"#,
        include_str!("../../../../../std/core/Option.terl"),
        include_str!("../../../../../std/core/Result.terl"),
        include_str!("../../../../../std/collections/List.terl"),
    ]);
}

#[test]
fn mapped_result_identity_survives_consecutive_refutable_let_bindings() {
    check_sources(&[
        r#"
module mapped_result_identity.
import mapped_result_identity.Failure.
import mapped_result_identity.Provider.{make}.
import std.core.Result.{Err, Ok}.
import type mapped_result_identity.ConfigViolation.{ConfigViolation}.
import type mapped_result_identity.Failure.{Failure}.
import type std.core.Result.{Result}.
make_config(): Result[Int, ConfigViolation] -> Ok(6).
run(): Result[Int, Failure] ->
    when {
        Ok(config) <- case make_config() {
            Err(_) -> Err(Failure.CONFIG);
            Ok(value) -> Ok(value)
        };
        Ok(output) <- make(config)
    } else {
        Err(reason) -> Err(reason);
        _ -> Err(Failure.PATTERN)
    };
    Ok(output).
pub check(): Bool ->
    run() == Ok(7).
"#,
        r#"
module mapped_result_identity.ConfigViolation.
pub type ConfigViolation: Int = INVALID = 1.
"#,
        r#"
module mapped_result_identity.Failure.
pub type Failure: Int = CONFIG = 2 | PATTERN = 3.
"#,
        r#"
module mapped_result_identity.Provider.
import type mapped_result_identity.Failure.{Failure}.
import std.core.Result.Ok.
import type std.core.Result.{Result}.
pub make(value: Int): Result[Int, Failure] -> Ok(value + 1).
"#,
        include_str!("../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn suspending_condition_result_survives_refutable_let_binding() {
    check_sources(&[
        r#"
module suspending_condition_result.
import std.core.Result.{Err, Ok}.
import std.vm.Process.
import type std.core.Result.{Result}.
state(): String ->
    let _yielded = Process.yield_now();
    "ready".
run(): Result[Unit, String] ->
    when {
        Ok(_admitted) <- if {
            state() == "failed" -> Err("failed");
            true -> Ok(Unit)
        }
    } else {
        Err(reason) -> Err(reason);
        _ -> Err("pattern")
    };
    Ok(Unit).
pub check(): Bool -> run() == Ok(Unit).
"#,
        include_str!("../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn contextual_option_identity_survives_case_if_and_record_storage() {
    check_sources(&[
        r#"
module contextual_option_identity_if.
import std.core.Option.{None, Some}.
import std.core.Result.{Err, Ok}.
import type std.core.Option.{Option}.
import type std.core.Result.{Result}.
pub struct Evidence { value: Int }.
pub struct Holder { latest: Option[Evidence] }.
make_evidence(accepted: Bool): Result[Evidence, Int] ->
    if { accepted -> Ok(Evidence {value: 42}); true -> Err(1) }.
build(warm: Bool): Holder ->
    let evidence = if {
        not warm -> None;
        true -> case make_evidence(true) {
            Err(_) -> None;
            Ok(value) -> Some(value)
        }
    };
    Holder {latest: evidence}.
pub check(): Bool ->
    case build(false).latest { None -> true; Some(_) -> false }
        and case build(true).latest {
            Some(evidence) -> evidence.value == 42;
            None -> false
        }.
"#,
        include_str!("../../../../../std/core/Option.terl"),
        include_str!("../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn contextual_option_identity_survives_imported_constructor_result_storage() {
    check_sources(&[
        r#"
module contextual_option_constructor.
import contextual_option_constructor.Quantity.Quantity.
import std.core.Option.{None, Some}.
import std.core.Result.{Ok}.
import type contextual_option_constructor.Quantity.{Quantity}.
import type std.core.Option.{Option}.
import type std.core.Result.{Result}.
pub type Failure = Atom["failure"].
pub struct Projection { required: Option[Quantity] }.
pub constructor ProjectionAtPosition {
    (required_units: Int): Result[Projection, Failure] ->
        let required = if {
            required_units > 0 -> Some(Quantity(required_units));
            true -> None
        };
        Ok(Projection {required: required})
}.
pub check(): Bool ->
    (case ProjectionAtPosition(7) {
        Ok(projection) -> case projection.required {
            Some(quantity) -> quantity.units == 7;
            None -> false
        };
        _ -> false
    }) and (case ProjectionAtPosition(0) {
        Ok(projection) -> projection.required == None;
        _ -> false
    }).
"#,
        r#"
module contextual_option_constructor.Quantity.
pub struct Quantity { units: Int }.
pub constructor Quantity {
    (units: Int): Quantity -> Quantity {units: units}
}.
"#,
        include_str!("../../../../../std/core/Option.terl"),
        include_str!("../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn contextual_option_identity_survives_nested_cases_and_record_storage() {
    check_sources(&[
        r#"
module contextual_option_identity.
import contextual_option_identity.Evidence.make_evidence.
import std.core.Option.{None, Some}.
import std.core.Result.{Err, Ok}.
import type contextual_option_identity.Evidence.{Evidence}.
import type std.core.Option.{Option}.
import type std.core.Result.{Result}.
pub struct Holder { latest: Option[Evidence] }.
score(warm: Bool): Option[Int] ->
    if { warm -> Some(1); true -> None }.
build(warm: Bool, accepted: Bool): Result[Holder, Int] ->
    let evidence = case score(warm) {
        None -> None;
        Some(_) -> case make_evidence(accepted) {
            Err(_) -> None;
            Ok(value) -> Some(value)
        }
    };
    if {
        warm and evidence == None -> Err(2);
        true -> Ok(Holder {latest: evidence})
    }.
pub check(): Bool ->
    case build(false, true) {
        Ok(holder) -> case holder.latest { None -> true; Some(_) -> false };
        Err(_) -> false
    }
        and case build(true, false) { Err(2) -> true; _ -> false }
        and case build(true, true) {
            Ok(holder) -> case holder.latest {
                Some(evidence) -> evidence.value == 42;
                None -> false
            };
            Err(_) -> false
        }.
"#,
        r#"
module contextual_option_identity.Evidence.
import std.core.Result.{Err, Ok}.
import type std.core.Result.{Result}.
pub struct Evidence { value: Int }.
pub make_evidence(accepted: Bool): Result[Evidence, Int] ->
    if { accepted -> Ok(Evidence {value: 42}); true -> Err(1) }.
"#,
        include_str!("../../../../../std/core/Option.terl"),
        include_str!("../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn contextual_option_identity_survives_nested_cases_and_direct_return() {
    check_sources(&[
        r#"
module contextual_option_direct_return.
import std.core.Option.{None, Some}.
import type std.core.Option.{Option}.
pub struct Evidence { value: Int }.
sample(): Option[Evidence] ->
    let evidence = case true {
        false -> None;
        true -> case false {
            false -> Some(Evidence {value: 7});
            true -> None
        }
    };
    evidence.
pub check(): Bool -> sample() == Some(Evidence {value: 7}).
"#,
        include_str!("../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn restored_mixed_union_bodies_are_managed_beside_generic_aggregate_results() {
    let modules = check_sources_with_core_mutator(
        &[
            r#"
module mixed_union_result.
import mixed_union_result.Failure.{ConfigMismatch, DetailedFailure}.
import mixed_union_result.Transition.
import std.core.Result.{Err, Ok}.
import type mixed_union_result.Failure.{Failure}.
import type mixed_union_result.Transition.{Transition}.
import type std.core.Result.{Result}.
pub struct Model { config: Int }.
pub struct State { config: Int, value: Int }.
pub struct Observation { value: Int }.
pub (model: Model) observe(
    state: State,
): Result[Transition[State, Observation], Failure] ->
    if {
        state.config != model.config -> Err(ConfigMismatch());
        true -> Ok(Transition(state, State {config: state.config, value: 42}, Observation {value: 7}))
    }.
fail_detail(): Result[Transition[State, Observation], Failure] -> Err(DetailedFailure(42)).
pub check(): Bool ->
    (case Model {config: 1}.observe(State {config: 2, value: 0}) {
        Err(ConfigMismatch()) -> true;
        _ -> false
    }) and (case Model {config: 1}.observe(State {config: 1, value: 0}) {
        Ok(transition) -> transition.current.value == 42 and transition.observation.value == 7;
        _ -> false
    }) and (case fail_detail() {
        Err(DetailedFailure(code)) -> code == 42;
        _ -> false
    }).
"#,
            r#"
module mixed_union_result.Failure.
pub type ConfigMismatchTag = Atom["config_mismatch"].
pub type InvalidModelTag = Atom["invalid_model"].
pub type InvalidStateTag = Atom["invalid_state"].
pub type InvalidInputTag = Atom["invalid_input"].
pub type ObservationRejectedTag = Atom["observation_rejected"].
pub type TransitionRejectedTag = Atom["transition_rejected"].
pub type DetailTag = Atom["detail"].
pub type Failure =
      InvalidModelTag
    | InvalidStateTag
    | InvalidInputTag
    | ConfigMismatchTag
    | ObservationRejectedTag
    | TransitionRejectedTag
    | {DetailTag, Int}.
pub constructor ConfigMismatch {
    (): Failure -> ConfigMismatchTag
}.
pub constructor DetailedFailure {
    (code: Int): Failure -> {DetailTag, code}
}.
"#,
            r#"
module mixed_union_result.Transition.
pub struct Transition[State, Observation] {
    previous: State,
    current: State,
    observation: Observation,
}.
pub constructor Transition[State, Observation] {
    (previous: State, current: State, observation: Observation): Transition[State, Observation] ->
        Transition {previous: previous, current: current, observation: observation}
}.
"#,
            include_str!("../../../../../std/core/Result.terl"),
        ],
        |cores| {
            for core in cores {
                for constructor in &mut core.constructors {
                    constructor.physical_body = None;
                }
            }
        },
    );
    let variants = modules
        .iter()
        .flat_map(|module| &module.managed_layouts)
        .filter_map(|encoded| {
            crate::runtime::native_image::managed::decode_aggregate_layout(encoded)
                .ok()
                .and_then(|descriptor| descriptor.variant_name().map(str::to_string))
        })
        .collect::<Vec<_>>();
    for expected in ["Config_mismatch", "Detail"] {
        assert!(
            variants.iter().any(|variant| variant == expected),
            "missing physical mixed-union variant {expected}: {variants:?}"
        );
    }
}

#[test]
fn source_constructor_retains_explicit_empty_and_enclosing_type_arguments() {
    let modules = check_sources(&[r#"
module constructor_explicit_empty.
import std.collections.List.
pub type Items[T] = List[T].
pub constructor Items[T] {
    (...values: T): Items[T] -> values
}.
empty[T](): Items[T] -> Items[T]().
pub check(): Bool -> Items[Int]().length() == 0 and Items[String]().length() == 0
    and empty[Int]().length() == 0 and empty[String]().length() == 0.
"#]);
    let collections = modules
        .iter()
        .flat_map(|module| &module.managed_collections)
        .map(|encoded| {
            crate::runtime::native_image::managed::decode_collection_layout(encoded)
                .expect("decode retained collection type")
                .canonical_type()
                .to_string()
        })
        .collect::<Vec<_>>();
    for expected in ["List(Int)", "List(String)"] {
        assert!(
            collections.iter().any(|ty| ty == expected),
            "{expected}: {collections:?}"
        );
    }
}

#[test]
fn source_constructor_explicit_type_arguments_reach_default_arguments() {
    check_source(
        r#"
module constructor_explicit_defaults.
import std.collections.List.
pub type Items[T] = List[T].
pub constructor Items[T] {
    (values: List[T] = []): Items[T] -> values
}.
pub check(): Bool -> Items[Int]().length() == 0 and Items[String]().length() == 0.
"#,
    );
}

#[test]
fn imported_constructor_retains_explicit_provider_type_arguments() {
    check_sources(&[
        r#"
module constructor_explicit_import.
import std.collections.List.
import sample.Provider.{Items, Element}.
pub check(): Bool -> Items[Element]().length() == 0 and Items[String]().length() == 0.
"#,
        r#"
module sample.Provider.
import std.collections.List.
pub struct Element { value: Int }.
pub type Items[T] = List[T].
pub constructor Items[T] {
    (...values: T): Items[T] -> values
}.
"#,
    ]);
}

#[test]
fn transparent_constructor_retains_explicit_empty_payload_type() {
    check_source(
        r#"
module constructor_explicit_alias.
import std.collections.List.
pub type Wrapped[T] = {Atom["wrapped"], values: List[T]}.
empty[T](): Wrapped[T] -> Wrapped[T]([]).
pub check(): Bool ->
    (case Wrapped[Int]([]) { Wrapped(values) -> values.length() == 0 })
    and (case Wrapped[String]([]) { Wrapped(values) -> values.length() == 0 })
    and (case empty[String]() { Wrapped(values) -> values.length() == 0 }).
"#,
    );
}

#[test]
fn struct_constructor_retains_explicit_empty_payload_type() {
    let modules = check_sources(&[r#"
module constructor_explicit_struct.
import std.collections.List.
pub struct Wrapped[T] { values: List[T] }.
empty[T](): Wrapped[T] -> Wrapped[T](values = []).
count[T](value: Wrapped[T]): Int -> value.values.length().
pub check(): Bool -> Wrapped[Int](values = []).values.length() == 0
    and count[Int](empty[Int]()) == 0 and count[String](empty[String]()) == 0.
"#]);
    let layouts = modules
        .iter()
        .flat_map(|module| &module.managed_layouts)
        .map(|encoded| {
            crate::runtime::native_image::managed::decode_aggregate_layout(encoded)
                .expect("decode concrete struct")
                .canonical_type()
                .to_string()
        })
        .collect::<Vec<_>>();
    for expected in [
        "Apply(constructor_explicit_struct.Wrapped;Int)",
        "Apply(constructor_explicit_struct.Wrapped;String)",
    ] {
        assert!(
            layouts.iter().any(|ty| ty == expected),
            "{expected}: {layouts:?}"
        );
    }
}

#[test]
fn source_constructor_executes_its_body() {
    check_source(
        r#"
module constructor_body.
pub type Adjusted = Int.
pub constructor Adjusted {
    (value: Int): Adjusted -> value + 2
}.
pub check(): Bool -> Adjusted(40) == 42.
"#,
    );
}

#[test]
fn private_alias_and_struct_constructors_retain_local_representation() {
    check_source(
        r#"
module private_constructor_representations.
import std.collections.List.
type Hidden = Int.
constructor Hidden { (value: Int): Hidden -> value + 2 }.
type Items[T] = List[T].
constructor Items[T] { (...values: T): Items[T] -> values }.
struct Boxed[T] { values: List[T] }.
pub check(): Bool -> Hidden(40) == 42 and Items[String]().length() == 0
    and Boxed[Int](values = []).values.length() == 0.
"#,
    );
}

#[test]
fn source_constructor_executes_defaults() {
    check_source(
        r#"
module constructor_defaults.
pub type Adjusted = Int.
pub constructor Adjusted {
    (value: Int = 20, extra: Int = 22): Adjusted -> value + extra
}.
pub check(): Bool -> Adjusted() == 42 and Adjusted(30) == 52 and Adjusted(30, 12) == 42.
"#,
    );
}

#[test]
fn source_constructor_retains_generic_body() {
    check_source(
        r#"
module constructor_generic.
pub type Identity[T] = T.
pub constructor Identity[T] {
    (value: T): Identity[T] -> value
}.
pub check(): Bool -> Identity(42) == 42 and Identity(true).
"#,
    );
}

#[test]
fn source_constructor_packs_variadic_arguments() {
    check_source(
        r#"
module constructor_variadic.
import std.collections.List.
pub type Count = Int.
pub constructor Count {
    (...values: Int): Count -> values.length() + 2
}.
pub check(): Bool -> Count() == 2 and Count(10, 20, 30) == 5.
"#,
    );
}

#[test]
fn source_constructor_uses_internal_struct_initializer() {
    check_source(
        r#"
module constructor_struct.
pub struct Value { number: Int }.
pub constructor Value {
    (input: Int): Value -> Value(number = input + 2)
}.
pub check(): Bool -> Value(40).number == 42.
"#,
    );
}

#[test]
fn source_constructor_orders_named_arguments() {
    check_source(
        r#"
module constructor_named.
pub type Difference = Int.
pub constructor Difference {
    (left: Int, right: Int = 2): Difference -> left - right
}.
pub check(): Bool -> Difference(right = 8, left = 50) == 42 and Difference(left = 44) == 42.
"#,
    );
}

fn check_source(source: &str) {
    check_sources(&[source]);
}

#[test]
fn imported_constructor_reaches_private_provider_helpers() {
    check_sources(&[
        r#"
module constructor_import.
import sample.Provider.{Adjusted}.
pub check(): Bool -> Adjusted(extra = 2, value = 40) == 42 and Adjusted(40) == 42.
"#,
        r#"
module sample.Provider.
pub type Adjusted = Int.
offset(value: Int, extra: Int): Int -> value + extra.
pub constructor Adjusted {
    (value: Int, extra: Int = 2): Adjusted -> offset(value, extra)
}.
"#,
    ]);
}

#[test]
fn source_constructor_body_can_suspend() {
    check_source(
        r#"
module constructor_yield.
import std.vm.Process.
pub type Adjusted = Int.
pub constructor Adjusted {
    (value: Int): Adjusted -> let _yielded = Process.yield_now(); value + 2
}.
pub check(): Bool -> Adjusted(40) == 42.
"#,
    );
}

#[test]
fn source_constructor_clauses_use_checked_arity() {
    check_source(
        r#"
module constructor_overload.
pub type Adjusted = Int.
pub constructor Adjusted {
    (value: Int): Adjusted -> value + 2;
    (value: Bool, extra: Int): Adjusted -> if { value -> extra; true -> 0 }
}.
pub check(): Bool -> Adjusted(40) == 42 and Adjusted(true, 42) == 42 and Adjusted(false, 42) == 0.
"#,
    );
}

#[test]
fn source_constructor_retains_empty_generic_vararg_context() {
    check_source(
        r#"
module constructor_empty.
import std.collections.List.
pub type Items[T] = List[T].
pub constructor Items[T] {
    (...values: T): Items[T] -> values
}.
integers(): Items[Int] -> Items().
pub check(): Bool -> integers().length() == 0 and Items(1, 2).length() == 2.
"#,
    );
}

#[test]
fn source_constructor_infers_phantom_union_argument_from_result_context() {
    check_sources(&[
        r#"
module constructor_phantom_union_test.
import sample.phantom.Failure.{GeneralFailure}.
import std.core.Result.{Err}.
import type sample.phantom.Failure.{Failure}.
import type std.core.Result.{Result}.
pub trait Provider[Source, Value, Reason] {
    failure_code(source: Source): Reason.
}.
pub type TestReason: Int = UNAVAILABLE = 7.
pub struct NumberProvider implements Provider[NumberProvider, Int, TestReason] {}.
pub constructor NumberProvider { (): NumberProvider -> NumberProvider {} }.
pub (source: NumberProvider) failure_code(): TestReason -> TestReason.UNAVAILABLE.
run[Source, Value, Reason](source: Source, fallback: Value, reason: Reason)[Provider[Source, Value, Reason]]: Result[Value, Failure[Reason]] ->
    Err(GeneralFailure(42)).
pub check(): Bool ->
    let result = run(NumberProvider(), 0, TestReason.UNAVAILABLE);
    result == Err(GeneralFailure(42))
        and case result {
            Err(GeneralFailure(code)) -> code == 42;
            _ -> false
        }.
"#,
        r#"
module sample.phantom.Failure.
pub type SpecificTag = Atom["specific"].
pub type GeneralTag = Atom["general"].
pub type Failure[Reason] = {SpecificTag, Reason} | {GeneralTag, Int}.
pub constructor GeneralFailure[Reason] {
    (code: Int): Failure[Reason] -> {GeneralTag, code}
}.
"#,
        include_str!("../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn missing_source_constructor_body_is_not_a_layout_fallback() {
    let syntax = parse_module_as_syntax_output(
        "module missing_constructor. pub type Adjusted = Int. pub constructor Adjusted { (value: Int): Adjusted -> value + 2 }. pub check(): Bool -> Adjusted(40) == 42."
    ).expect("parse constructor");
    let interfaces = checked_in_std_interfaces_for_module(&syntax);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let mut core = lower_syntax_module_output_to_core(&syntax, &resolved);
    core.functions.retain(|function| function.name == "check");
    let error = NativeModule::lower_application(&[&core])
        .expect_err("missing body must fail before linking");
    assert!(
        error.contains("error[native_ir.constructor_body]"),
        "{error}"
    );
}

#[test]
fn generic_constructor_infers_struct_initializer_arguments() {
    check_source(
        r#"
module constructor_struct_arguments.
import std.collections.List.
pub struct Entry { value: Int }.
pub type Items[T] = List[T].
pub constructor Items[T] {
    (...values: T): Items[T] -> values
}.
pub check(): Bool -> Items[Entry](Entry(value = 42)).length() == 1.
"#,
    );
}

#[test]
fn result_recursively_registers_concrete_generic_nominal_payload() {
    let modules = check_sources(&[
        r#"
module generic_result_payload.
import std.core.Result.{Ok}.
import type std.core.Result.{Result}.
pub struct Transition[State, Observation] {
    state: State,
    observation: Observation,
}.
pub constructor Transition[State, Observation] {
    (state: State, observation: Observation): Transition[State, Observation] ->
        Transition {state: state, observation: observation}
}.
pub (transition: Transition[State, Observation]) state(): State -> transition.state.
pub (transition: Transition[State, Observation]) observation(): Observation ->
    transition.observation.
pub struct State { count: Int }.
pub struct Observation { value: Int }.
produce(): Result[Transition[State, Observation], Int] ->
    Ok(Transition(State {count: 1}, Observation {value: 2})).
pub check(): Bool ->
    case produce() {
        Ok(transition) ->
            transition.state().count == 1 and transition.observation().value == 2;
        _ -> false
    }.
"#,
        include_str!("../../../../../std/core/Result.terl"),
    ]);
    let semantic_types = modules
        .iter()
        .flat_map(|module| &module.managed_layouts)
        .map(|encoded| {
            crate::runtime::native_image::managed::decode_aggregate_layout(encoded)
                .expect("decode managed layout")
                .canonical_type()
                .to_string()
        })
        .collect::<Vec<_>>();
    assert!(semantic_types.iter().any(|semantic| {
        semantic.contains("generic_result_payload.State")
            && semantic.contains("generic_result_payload.Observation")
    }));
    assert!(
        semantic_types
            .iter()
            .all(|semantic| !semantic.contains("Named(State)")
                && !semantic.contains("Named(Observation)")),
        "open generic layout leaked into image metadata: {semantic_types:#?}"
    );
}

#[test]
fn provider_local_intrinsic_calls_use_the_registered_operation() {
    check_source(
        r#"
module std.collections.List.
pub length(values: List[Int]): Int -> 0.
pub check(): Bool -> length([10, 20, 30]) == 3.
"#,
    );
}

pub(super) fn checked_provider(source: &str) -> crate::terlan_typeck::CoreModule {
    let syntax = parse_module_as_syntax_output(source).expect("parse library provider");
    let interfaces = checked_in_std_interfaces_for_module(&syntax);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    lower_syntax_module_output_to_core(&syntax, &resolved)
}

#[test]
fn loaded_primitive_providers_do_not_execute_receiver_placeholder_bodies() {
    check_sources(&[
        r#"
module loaded_string_primitives.
import std.core.String.
import std.core.Option.{Some, None}.
import type std.core.Option.
clean(value: String): String -> value.trim().
from_option(value: Option[String]): String ->
    case value { Some(text) -> text.trim(); None -> "" }.
pub check(): Bool ->
    clean("  direct  ") == "direct"
        and from_option(Some("  pattern  ")) == "pattern"
        and from_option(None) == "".
"#,
        include_str!("../../../../../std/core/String.terl"),
        include_str!("../../../../../std/core/Option.terl"),
    ]);
}

pub(super) fn check_sources(sources: &[&str]) -> Vec<NativeModule> {
    check_sources_with_core_mutator(sources, |_| {})
}

/// Compiles multiple independent `check/0` roots through one native application.
pub(super) fn check_source_roots(sources: &[&str], root_indices: &[usize]) -> Vec<NativeModule> {
    check_sources_with_core_mutator_and_roots(sources, root_indices, |_| {})
}

fn check_sources_with_core_mutator(
    sources: &[&str],
    mutate: impl FnOnce(&mut Vec<crate::terlan_typeck::CoreModule>),
) -> Vec<NativeModule> {
    check_sources_with_core_mutator_and_roots(sources, &[0], mutate)
}

fn check_sources_with_core_mutator_and_roots(
    sources: &[&str],
    root_indices: &[usize],
    mutate: impl FnOnce(&mut Vec<crate::terlan_typeck::CoreModule>),
) -> Vec<NativeModule> {
    let syntaxes = sources
        .iter()
        .map(|source| parse_module_as_syntax_output(source).expect("parse source constructor"))
        .collect::<Vec<_>>();
    let mut interfaces = syntaxes
        .iter()
        .flat_map(checked_in_std_interfaces_for_module)
        .collect::<std::collections::HashMap<_, _>>();
    for syntax in &syntaxes {
        let interface = syntax_module_output_to_interface(syntax);
        interfaces.insert(interface.module.clone(), interface);
    }
    crate::formal_pipeline::interface_contract::expand_interface_graph(&syntaxes, &mut interfaces);
    let mut cores = syntaxes
        .iter()
        .map(|syntax| {
            let resolved = resolve_syntax_module_output_with_interfaces(syntax, &interfaces).module;
            let (syntax, diagnostics) =
                crate::terlan_typeck::expand_syntax_includes(syntax.clone(), &resolved);
            assert!(diagnostics.is_empty(), "{diagnostics:#?}");
            let resolved =
                resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
            let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
            assert!(diagnostics.is_empty(), "{diagnostics:#?}");
            lower_syntax_module_output_to_core(&syntax, &resolved)
        })
        .collect::<Vec<_>>();
    mutate(&mut cores);
    assert!(
        !root_indices.is_empty(),
        "native source roots cannot be empty"
    );
    let roots = root_indices
        .iter()
        .map(|index| {
            cores
                .get(*index)
                .unwrap_or_else(|| panic!("native source root index {index} is absent"))
                .module
                .clone()
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        roots.len(),
        root_indices.len(),
        "native source roots must be unique"
    );
    let retained = roots
        .iter()
        .map(|root| (root.clone(), "check".to_string(), 0))
        .collect::<Vec<_>>();
    super::prune_application_to_function_roots(&mut cores, &retained)
        .expect("retain source constructor dependencies");
    let modules = NativeModule::lower_application(&cores.iter().collect::<Vec<_>>())
        .unwrap_or_else(|error| {
            panic!(
                "lower constructor body: {error}; source CoreIR: {}",
                cores[0].contract_text()
            )
        });
    let application = roots.first().expect("native source application root");
    let object =
        emit_native_application_object(application, &modules).expect("emit constructor body");
    let check_exports = roots
        .iter()
        .map(|root| {
            let module = modules
                .iter()
                .find(|module| &module.name == root)
                .unwrap_or_else(|| panic!("native source root `{root}` was not lowered"));
            let exports = module
                .functions
                .iter()
                .filter(|function| {
                    function.public
                        && function.source_function == "check"
                        && function.source_arity == 0
                })
                .map(|function| function.export_id)
                .collect::<Vec<_>>();
            assert_eq!(
                exports.len(),
                1,
                "native source root `{root}` must retain one public check export"
            );
            exports[0]
        })
        .collect::<Vec<_>>();
    let invocations = check_exports
        .into_iter()
        .map(|export_id| NativeObjectInvocation {
            export_id,
            arguments: vec![],
            expected_status: status::OK,
            expected_result: Some(1),
        })
        .collect::<Vec<_>>();
    assert_managed_native_object_invocations(application, &modules, &object, &invocations);
    modules
}
