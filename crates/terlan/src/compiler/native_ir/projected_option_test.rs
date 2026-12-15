//! Contextual option construction from nested nominal projections.

#[test]
fn projected_integer_option_lowers_inside_composed_result_control() {
    super::source_constructor_test::check_sources(&[
        r#"
module projected_option.Application.

import std.core.Option.{None, Some}.
import std.core.Result.{Err, Ok}.
import std.vm.Process.
import std.core.Option.{Option}.
import std.core.Result.{Result}.

pub struct Quantity { units: Int }.
pub struct Fill { quantity: Quantity }.
pub constructor Quantity { (units: Int): Quantity -> Quantity {units: units} }.
pub constructor Fill {
    (units: Int): Fill -> Fill {quantity: Quantity(units)}
}.

missing(): Option[Int] -> None.

project(fill: Fill, enabled: Bool): Result[Int, Int] ->
    if {
        enabled ->
            let existing = missing();
            let change = case existing {
                None ->
                    let projected = if {
                        enabled -> Some(fill.quantity.units);
                        true -> None
                    };
                    case projected {
                        None -> Err(1);
                        Some(value) -> Ok(value)
                    };
                Some(value) -> Ok(value)
            };
            case change {
                Err(reason) -> Err(reason);
                Ok(value) -> Ok(value)
            };
        true -> Err(2)
    }.

project_after_yield(fill: Fill, enabled: Bool): Result[Int, Int] ->
    let projected = if {
        enabled -> Some(fill.quantity.units);
        true -> None
    };
    let _yielded = Process.yield_now();
    case projected {
        None -> Err(1);
        Some(value) -> Ok(value)
    }.

pub check(): Bool ->
    project(Fill(42), true) == Ok(42)
        and project_after_yield(Fill(43), true) == Ok(43).
"#,
        include_str!("../../../../../std/core/Option.terl"),
        include_str!("../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn nested_case_option_local_retains_checked_union_identity() {
    super::source_constructor_test::check_sources(&[
        r#"
module nested_case_option_local.

import std.core.Option.{None, Some}.
import std.core.Option.{Option}.

collect(values: List[Option[String]]): Option[List[String]] ->
    case values {
        [] -> Some([]);
        [value | rest] ->
            let type_name = case value {
                Some(name) where name != "_" -> Some(name);
                _ -> case rest {
                    [Some(name) | _] where name != "_" -> Some(name);
                    _ -> None
                }
            };
            when {
                Some(name) <- type_name;
                Some(names) <- collect(rest)
            } else {
                _ -> None
            };
            Some([name | names])
    }.

pub check(): Bool ->
    collect([Some("Int"), Some("String")]) == Some(["Int", "String"])
        and collect([Some("Int"), None]) == None.
"#,
        include_str!("../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn nested_envelope_preserves_option_across_suspension() {
    super::source_constructor_test::check_sources(&[
        r#"
module nested_envelope.

import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
import std.vm.Process.

pub struct Payload { value: Int }.
pub type Unavailable.
pub type Invalid.
pub type Absent.
pub type Present = {Atom["present"], payload: Option[Payload]}.
pub type Failure = Unavailable | Invalid.
pub type Envelope = Present | Absent.

consume(input: Result[Option[Payload], Failure]): Int ->
    let current = case input {
        Ok(accepted) -> case accepted {
            Some(payload) -> Present(Some(payload));
            None -> Present(None)
        };
        Err(_) -> Absent
    };
    Process.yield_now();
    case current {
        Present(accepted) -> case accepted {
            Some(payload) -> payload.value;
            None -> -1
        };
        Absent -> -2
    }.

pub check(): Bool ->
    consume(Ok(Some(Payload {value: 71}))) == 71
        and consume(Ok(None)) == -1
        and consume(Err(Unavailable)) == -2.
"#,
        include_str!("../../../../../std/core/Option.terl"),
        include_str!("../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn optional_pair_from_nested_list_case_checks_both_payloads_and_none() {
    super::source_constructor_test::check_sources(&[
        r#"
module projected_option.Pair.
import std.collections.List.{List}.
import std.core.Option.{Some, None}.

lookup(xs: List[Float]): Float ->
    when {
        Some({value, tail}) <- case xs {
            [] -> Some({100.0, []});
            [a | rest] -> case rest {
                [b | _] -> Some({a + b, rest});
                _ -> None
            }
        }
    } else { _ -> -1.0 };
    value.

pub check(): Bool ->
    lookup([]) == 100.0 and lookup([2.0, 3.0]) == 5.0 and lookup([2.0]) == -1.0.
"#,
        include_str!("../../../../../std/core/Option.terl"),
    ]);
}
