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
