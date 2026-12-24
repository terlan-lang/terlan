//! Exercise source constructors through both selection and native execution.
use super::{caller_type, run_domains, run_with_modules};

#[test]
fn reordered_constructor_defaults_preserve_value_domains() {
    run_domains(
        r#"struct Parcel[T] { item: T, alternate: Bool }.
constructor Parcel[T] {
    (first: T, second: T, alternate: Bool = false): Parcel[T] ->
        Parcel {item: if {alternate -> second; _ -> first}, alternate: alternate}
}.
"#,
        |i| {
            format!(
                r#"let ordinary = Parcel(second = b, first = a);
    let explicit = Parcel(alternate = flag, second = b, first = a);
    Domains.scalar{i}(ordinary.item) and Domains.scalar{i}(explicit.item)
        and ordinary.item == a and ordinary.alternate == false
        and explicit.item == (if {{flag -> b; _ -> a}}) and explicit.alternate == flag"#
            )
        },
    );
}

#[test]
fn imported_constructor_helpers_preserve_value_domains() {
    run_with_modules(
        &[(
            "Parcels",
            r#"module provider.Parcels.
pub struct Parcel[T] { item: T }.
choose[T](flag: Bool, first: T, second: T): T -> if {flag -> first; _ -> second}.
pub constructor Parcel[T] {
    (first: T, second: T, use_first: Bool = true): Parcel[T] ->
        Parcel {item: choose(use_first, first, second)}
}.
"#,
        )],
        "import provider.Parcels.{Parcel as Envelope}.\n",
        |i| {
            format!(
                r#"let ordinary = Envelope(a, b);
    let explicit = Envelope(second = b, use_first = flag, first = a);
    Domains.scalar{i}(ordinary.item) and Domains.scalar{i}(explicit.item)
        and ordinary.item == a and explicit.item == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn delegated_constructor_initializers_preserve_value_domains() {
    run_with_modules(
        &[(
            "Envelopes",
            r#"module provider.Envelopes.
pub struct Envelope[T] { item: T, count: Int }.
pub constructor Envelope[T] {
    (value: T): Envelope[T] -> Envelope(value, 5);
    (value: T, offset: Int): Envelope[T] -> Envelope(count = offset + 1, item = value)
}.
"#,
        )],
        "import provider.Envelopes.Envelope.\n",
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let delegated = Envelope(selected);
    let direct = Envelope(b, 8);
    Domains.scalar{i}(delegated.item) and Domains.scalar{i}(direct.item)
        and delegated.item == selected and direct.item == b
        and delegated.count == 6 and direct.count == 9"#
            )
        },
    );
}

#[test]
fn suspended_constructor_bodies_preserve_value_domains() {
    run_domains(
        r#"import std.vm.Process.
struct Parcel[T] { item: T }.
constructor Parcel[T] {
    (value: T): Parcel[T] ->
        let _parked = Process.yield_now();
        Parcel {item: value}
}.
"#,
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let parcel = Parcel(selected);
    Domains.scalar{i}(parcel.item) and parcel.item == selected"#
            )
        },
    );
}

const ITEMS: &str = r#"type Items[T] = List[T].
constructor Items[T] { (...values: T): Items[T] -> values }.
"#;

#[test]
fn packed_constructor_arguments_preserve_value_domains() {
    run_domains(ITEMS, |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    let values = Items(selected, b, a);
    Domains.items{i}(values) and values == [selected, b, a]"#
        )
    });
}

#[test]
fn empty_variadic_constructors_preserve_value_domains() {
    let source = format!(
        "import std.vm.{{Bytes, BitString}}.\nimport std.core.Option.Option.\nimport std.core.Result.Result.\n{ITEMS}empty[T](): Items[T] -> Items[T]().\n"
    );
    run_domains(&source, |i| {
        let ty = caller_type(i);
        format!(
            r#"let values = if {{flag -> Items[{ty}](); _ -> empty[{ty}]()}};
    Domains.items{i}(values) and values.length() == 0"#
        )
    });
}

#[test]
fn empty_list_producers_preserve_value_domains() {
    run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.Option.
import std.core.Result.Result.
keep[T](values: List[T]): List[T] -> values.
empty[T](): List[T] -> [].
forward[T](): List[T] -> empty[T]().
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let explicit = if {{flag -> keep[{ty}]([]); _ -> forward[{ty}]()}};
    let declared = declared{i}();
    Domains.items{i}(explicit) and Domains.items{i}(declared)
        and explicit.length() == 0 and declared.length() == 0.
declared{i}(): List[{ty}] -> []"#
            )
        },
    );
}

#[test]
fn fallible_constructors_keep_success_values_and_distinct_error_owners() {
    run_with_modules(
        &[(
            "Parcels",
            r#"import std.core.Option.{None, Option, Some}.
import std.core.Result.{Err, Ok, Result}.
module provider.Parcels.
pub type Inner: Int = BAD = 1 | OTHER = 2.
pub type Outer: Int = FAILED = 1 | REJECTED = 2.
pub struct Parcel[T] { item: T }.
pub constructor Parcel[T] {
    (value: T, accept: Bool): Result[Parcel[T], Inner] ->
        if {accept -> Ok(Parcel {item: value}); _ -> Err(Inner.BAD)}
}.
pub read[T](value: Option[T], fallback: T, allow: Bool, accept: Bool): Result[T, Outer] ->
    let pending = case value {
        None -> Parcel(fallback, true);
        Some(n) ->
            when {true <- allow} else {_ -> Err(Inner.OTHER)};
            Parcel(n, accept)
    };
    case pending {
        Ok(parcel) -> Ok(parcel.item);
        Err(reason) -> if {reason == Inner.BAD -> Err(Outer.REJECTED); _ -> Err(Outer.FAILED)}
    }.
"#,
        )],
        r#"import provider.Parcels.{read, Outer}.
import std.core.Option.{Some, None}.
import std.core.Result.{Ok, Err}.
"#,
        |i| {
            format!(
                r#"let value = if {{flag -> Some(a); _ -> None}};
    let answer = read(value, b, true, true);
    assert(read(Some(a), b, false, true) == Err(Outer.FAILED));
    assert(read(Some(b), a, true, false) == Err(Outer.REJECTED));
    case answer {{
        Ok(item) -> Domains.scalar{i}(item) and item == (if {{flag -> a; _ -> b}});
        _ -> false
    }}"#
            )
        },
    );
}

const JOINS: &str = r#"import std.core.Option.{None, Option, Some}.
import std.core.Result.{Err, Ok, Result}.
module provider.Joins.
pub wrap[T](item: Option[T]): Option[T] -> item.
pub transfer[T, E](item: Result[T, E]): Result[T, E] -> item.
pub present[T](item: Option[T], other: T): T -> case item {Some(v) -> v; None -> other}.
pub extract[T](item: Result[T, Bool], other: T): T -> case item {Ok(v) -> v; Err(_) -> other}.
pub recover[T](item: Result[Bool, T], other: T): T -> case item {Err(v) -> v; Ok(_) -> other}.
pub type Chosen[T] = {Atom["chosen"], value: T}.
pub type Skipped = Atom["skipped"].
pub type Selection[T] = Chosen[T] | Skipped.
pub pick[T](item: Selection[T], other: T): T -> case item {Chosen(v) -> v; _ -> other}.
"#;

fn joined(body: &str) {
    run_with_modules(
        &[("Joins", JOINS)],
        r#"import provider.Joins.{wrap, transfer, present, extract, recover, pick, Chosen}.
import std.core.Option.{Some, None}.
import std.core.Result.{Ok, Err}.
"#,
        |i| {
            format!(
                r#"{body};
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn joined_optional_arms_keep_the_payload() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let answer = present(opt, b)");
}

#[test]
fn joined_optional_arms_in_reverse_keep_the_payload() {
    joined("let opt = if {flag -> None; _ -> Some(b)}; let answer = present(opt, a)");
}

#[test]
fn joined_success_arms_keep_the_payload() {
    joined("let res = if {flag -> Ok(a); _ -> Err(false)}; let answer = extract(res, b)");
}

#[test]
fn joined_failure_arms_keep_the_payload() {
    joined("let res = if {flag -> Ok(false); _ -> Err(b)}; let answer = recover(res, a)");
}

#[test]
fn joined_custom_arms_keep_the_payload() {
    joined("let val = if {flag -> Chosen(a); _ -> Atom[\"skipped\"]}; let answer = pick(val, b)");
}

#[test]
fn joined_optional_arms_infer_a_payload_without_a_fallback_argument() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let answer = case wrap(opt) {Some(v) -> v; None -> b}");
}

#[test]
fn joined_result_arms_infer_both_payloads_without_a_fallback_argument() {
    joined("let res = if {flag -> Ok(a); _ -> Err(b)}; let answer = case transfer(res) {Ok(v) -> v; Err(e) -> e}");
}
