use super::*;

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
        include_str!("../../../../../../std/core/GuardResult.terl"),
        include_str!("../../../../../../std/core/Effect.terl"),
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
        include_str!("../../../../../../std/collections/Map.terl"),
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
        include_str!("../../../../../../std/collections/Map.terl"),
    ]);
}

#[test]
fn qualified_option_payload_retains_managed_receiver_type() {
    let source = r#"
module qualified_option_payload.
import std.core.Option.{Some, None}.
import std.vm.Bytes.
make(): std.core.Option[std.vm.Bytes] -> Some(Bytes.from_list([1, 2])).
pub check(): Bool -> case make() { Some(value) -> value.length() == 2; None -> false }.
"#;
    check_sources(&[source]);
    check_sources(&[
        source,
        include_str!("../../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn exhaustive_receiver_option_case_composes_after_suspension() {
    check_sources(&[
        r#"
module suspending_receiver_option_case.
import app.Model.{count, current, current_state, make, value}.
import std.core.Option.{None, Some}.
import std.core.Option.{Option}.
import app.Model.{Transition}.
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
import std.core.Option.{Option}.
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
        include_str!("../../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn typed_scalar_owner_defers_nested_case_to_control_lowering() {
    let case = crate::terlan_typeck::CoreExpr::Case {
        scrutinee: Box::new(crate::terlan_typeck::CoreExpr::Int(1)),
        clauses: vec![
            crate::terlan_typeck::CoreCaseClause {
                binding_success: false,
                pattern: crate::terlan_typeck::CorePattern::Int(1),
                guard: None,
                body: crate::terlan_typeck::CoreExpr::Var("true".to_string()),
            },
            crate::terlan_typeck::CoreCaseClause {
                binding_success: false,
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
    let constructors = super::super::constructors::NativeConstructorLayouts::new();
    let lowered = super::super::collection_values::try_lower_typed_value(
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
import app.Direction.{Direction}.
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
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/collections/List.terl"),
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
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/collections/List.terl"),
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
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/collections/List.terl"),
    ]);
}

#[test]
fn unconstrained_empty_lists_retain_the_checked_bottom_type() {
    check_sources(&[r#"
module empty_list_bottom.
import std.collections.List.
import std.core.Option.{None, Some}.
observe[T](values: List[T], _predicate: (T) -> Bool): Bool -> values.is_empty().
choose[T](values: List[T], value: T): T ->
    case values.first() { Some(first) -> first; None -> value }.
pub check(): Bool ->
    let values = [];
    values.length() == 0
    and (case values.first() { None -> true; Some(_) -> false })
    and observe([], (value) -> value == value)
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
        include_str!("../../../../../../std/core/Option.terl"),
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
import std.collections.List.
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
    (value: F[A, E]) map[A, B, E](transform: (A) -> B): F[B, E].
    (value: F[A, E]) map_error[A, E, G](transform: (E) -> G): F[A, G].
}.
pub impl Mapper for Result {
    (value: Result[A, E]) map(transform: (A) -> B): Result[B, E] ->
        case value { Ok(x) -> Ok(transform(x)); Err(reason) -> Err(reason) }.
    (value: Result[A, E]) map_error(transform: (E) -> G): Result[A, G] ->
        case value { Ok(x) -> Ok(x); Err(reason) -> Err(transform(reason)) }.
}.
increment(value: Int): Int -> value + 1.
error_text(_problem: Problem): String -> "problem".
pub check(): Bool -> Ok(1).map(increment) == Ok(2)
    and Ok(1).map(increment) != Ok(3)
    and Err(Problem).map_error(error_text) == Err("problem")
    and Err(Problem).map_error(error_text) != Err("different").
"#,
        include_str!("../../../../../../std/core/Result.terl"),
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
import checked_result_failure.Failure.{Failure}.
import checked_result_failure.Model.{Parsed}.
import std.core.Result.{Result}.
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
        include_str!("../../../../../../std/core/Result.terl"),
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
import nested_result_binding.Change.{Change, ChangeFailure}.
import nested_result_binding.Item.{Item, ItemFailure}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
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
import std.core.Result.{Result}.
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
import nested_result_binding.Item.{Item}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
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
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/core/Result.terl"),
        include_str!("../../../../../../std/collections/List.terl"),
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
import mapped_result_identity.ConfigViolation.{ConfigViolation}.
import mapped_result_identity.Failure.{Failure}.
import std.core.Result.{Result}.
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
import mapped_result_identity.Failure.{Failure}.
import std.core.Result.Ok.
import std.core.Result.{Result}.
pub make(value: Int): Result[Int, Failure] -> Ok(value + 1).
"#,
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn suspending_condition_result_survives_refutable_let_binding() {
    check_sources(&[
        r#"
module suspending_condition_result.
import std.core.Result.{Err, Ok}.
import std.vm.Process.
import std.core.Result.{Result}.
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
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn contextual_option_identity_survives_case_if_and_record_storage() {
    check_sources(&[
        r#"
module contextual_option_identity_if.
import std.core.Option.{None, Some}.
import std.core.Result.{Err, Ok}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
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
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/core/Result.terl"),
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
import contextual_option_constructor.Quantity.{Quantity}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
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
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

/// Importing a single exported type retains its provider through native receiver dispatch.
#[test]
fn single_public_type_survives_module_import_and_receiver_dispatch() {
    check_sources(&[
        r#"module example.Main.
import example.Geometry.
pub double(point: Point): Int -> point.twice().
pub check(): Bool -> double(Geometry.origin(21)) == 42.
"#,
        r#"module example.Geometry.
struct Hidden { label: String }.
pub struct Point { x: Int }.
pub origin(x: Int): Point -> Point(x = x).
pub (point: Point) twice(): Int -> point.x + point.x.
"#,
    ]);
}
