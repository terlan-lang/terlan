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
bottom(): List[Never] -> [].
adapt[T](): List[T] -> bottom().
after_call[T](): List[T] -> let _prior = bottom(); [].
choose_empty[T](): List[T] -> if {true -> []; _ -> []}.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let explicit = if {{flag -> keep[{ty}]([]); _ -> forward[{ty}]()}};
    let declared = declared{i}();
    let adapted = if {{flag -> adapt[{ty}](); _ -> adapt{i}()}};
    let bound = if {{flag -> after_call[{ty}](); _ -> after_call{i}()}};
    let chosen = if {{flag -> choose_empty[{ty}](); _ -> choose_empty{i}()}};
    Domains.items{i}(explicit) and Domains.items{i}(declared)
        and Domains.items{i}(adapted) and Domains.items{i}(bound) and Domains.items{i}(chosen)
        and explicit.length() == 0 and declared.length() == 0
        and adapted.length() == 0 and bound.length() == 0 and chosen.length() == 0.
declared{i}(): List[{ty}] -> [].
adapt{i}(): List[{ty}] -> bottom().
after_call{i}(): List[{ty}] -> let _prior = bottom(); [].
choose_empty{i}(): List[{ty}] -> if {{false -> []; _ -> []}}"#
            )
        },
    );
    // Exercise the constructor adapter in its own program so all domains
    // fit within the same per-provider specialization limit as user code.
    run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.Option.
import std.core.Result.Result.
import std.collections.List.
construct[T](): List[T] -> List[T]().
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let constructed = if {{flag -> construct[{ty}](); _ -> relay{i}()}};
    Domains.items{i}(constructed) and constructed.length() == 0.
relay{i}(): List[{ty}] -> construct{i}().
construct{i}(): List[{ty}] -> List[{ty}]()"#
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
pub type Packet[T] = {Atom["packet"], value: Option[T]}.
pub map_option[T,U](item: Option[T], map: (T) -> U): Option[U] ->
    case item {Some(v) -> Some(map(v)); None -> None}.
pub map_success[T,U](item: Result[T, Bool], map: (T) -> U): Option[U] ->
    case item {Ok(v) -> Some(map(v)); Err(_) -> None}.
pub choose_nested[T](item: Option[Option[T]]): Option[T] ->
    case item {Some(opt) -> opt; None -> None}.
pub keep_custom[T](item: Selection[T]): Selection[T] -> item.
pub paired[T](item: {Bool, Option[T]}): Option[T] -> let {_, value} = item; value.
pub listing[T](items: List[Option[T]]): Option[T] ->
    case items { [first | _] -> first; _ -> None }.
pub stacked[T](item: Result[Option[T], Bool]): Option[T] ->
    case item { Ok(value) -> value; Err(_) -> None }.
pub folded[T](item: Option[Result[T, T]], other: T): T ->
    case item { Some(Ok(v)) -> v; Some(Err(e)) -> e; None -> other }.
pub type Maybe[T] = Option[T].
pub aliased[T](item: Maybe[T]): Option[T] -> item.
pub type Saved[T] = {Atom["saved"], value: T}.
pub type Pending[T] = {Atom["pending"], value: T}.
pub type Entry[T] = Saved[T] | Pending[T] | Atom["missing"].
pub fetch[T](item: Entry[T], other: T): T ->
    case item { Saved(v) -> v; Pending(v) -> v; _ -> other }.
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
        r#"import provider.Joins.{Packet, map_option, map_success, choose_nested, keep_custom, paired, listing, stacked, folded, aliased, fetch, Saved, Pending, wrap, transfer, present, extract, recover, pick, Chosen}.
import std.core.Option.{Option, Some, None}.
import std.vm.Process.
import std.core.Result.{Ok, Err}.
struct Envelope[T] { payload: Option[T] }.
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

#[test]
fn nested_join_inside_product() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let answer = case paired({flag, opt}) {Some(v) -> v; None -> b}");
}

#[test]
fn nested_join_inside_list() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let answer = case listing([opt]) {Some(v) -> v; None -> b}");
}

#[test]
fn nested_join_inside_result() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let res = if {flag -> Ok(opt); _ -> Err(false)}; let answer = case stacked(res) {Some(v) -> v; None -> b}");
}

#[test]
fn nested_join_inside_option() {
    joined("let res = if {flag -> Ok(a); _ -> Err(b)}; let opt = if {flag -> Some(res); _ -> None}; let answer = folded(opt, b)");
}

#[test]
fn nested_join_through_alias() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let answer = case aliased(opt) {Some(v) -> v; None -> b}");
}

#[test]
fn nested_join_subset_of_three_variants() {
    joined("let entry = if {flag -> Saved(a); _ -> Pending(b)}; let answer = fetch(entry, a)");
}

#[test]
fn nested_join_concrete_result_arm() {
    joined("let answer = extract(Ok(if {flag -> a; _ -> b}), b)");
}

#[test]
fn nested_join_concrete_custom_arm() {
    joined("let answer = pick(Chosen(if {flag -> a; _ -> b}), b)");
}

#[test]
fn nested_join_record_initializer() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let boxed = Envelope {payload: opt}; let answer = case boxed.payload {Some(v) -> v; None -> b}");
}

#[test]
fn nested_join_tagged_initializer() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let boxed = Packet(opt); let answer = case boxed {Packet(Some(v)) -> v; _ -> b}");
}

#[test]
fn nested_join_repeated_alias_head() {
    joined("let x = if {flag -> Some(a); _ -> None}; let y = if {flag -> Some(x); _ -> None}; let answer = case choose_nested(y) {Some(v) -> v; None -> b}");
}

#[test]
fn nested_join_distinct_custom_tags_without_fallback() {
    joined("let val = if {flag -> Chosen(a); _ -> Atom[\"skipped\"]}; let answer = case keep_custom(val) {Chosen(v) -> v; _ -> b}");
}

#[test]
fn nested_join_callback_inputs() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let mapped = map_option(opt, (v) -> v); let answer = case mapped {Some(v) -> v; None -> b}");
}

#[test]
fn nested_join_success_callback_inputs() {
    joined("let res = if {flag -> Ok(a); _ -> Err(false)}; let mapped = map_success(res, (v) -> v); let answer = case mapped {Some(v) -> v; None -> b}");
}

#[test]
fn nested_join_rejects_distinct_nominal_payload_owners() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    super::fs::write(root.join("src/provider/Joins.terl"), JOINS).unwrap();
    let mut source = String::from(
        r#"import provider.Domains.
import provider.Joins.{wrap}.
import std.core.Unit.
import std.collections.List.
import std.core.Option.{Some, None, Option}.
import std.core.Result.{Result}.
import std.vm.{Bytes, BitString}.
struct Left[T] { value: T }.
struct Right[T] { value: T }.
"#,
    );
    let mut lines = Vec::new();
    for i in 0..super::DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            "accept{i}(item: Option[Right[{ty}]]): Bool -> true.\n"
        ));
        lines.push(source.lines().count() + 1);
        source.push_str(&format!("wrong{i}(flag: Bool): Bool -> let opt = if {{flag -> Some(Left {{value: Domains.left{i}()}}); _ -> None}}; accept{i}(wrap(opt)).\n"));
    }
    super::fs::write(root.join("Rejected.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Rejected.terls"], false);
    assert!(!errors.contains("native_ir."), "{errors}");
    assert_eq!(
        errors
            .lines()
            .filter(|line| line.contains("Right[")
                && line.contains("could not match")
                && line.contains("Left["))
            .count(),
        lines.len(),
        "{errors}"
    );
    for line in lines {
        assert!(
            errors.contains(&format!("Rejected.terls:{line}:")),
            "{errors}"
        );
    }
}

#[test]
fn nested_join_result_in_case_binding() {
    joined("let res = case flag {true -> Ok(a); false -> Err(b)}; let opt = if {flag -> Some(res); _ -> None}; let answer = folded(opt, b)");
}

#[test]
fn nested_join_result_across_suspension() {
    joined("let res = if {flag -> Ok(a); _ -> Err(b)}; let _pause = Process.yield_now(); let opt = if {flag -> Some(res); _ -> None}; let answer = folded(opt, b)");
}

#[test]
fn nested_join_result_with_two_live_arms() {
    joined("let res = if {flag -> Ok(a); _ -> Err(b)}; let opt = if {flag -> Some(res); _ -> Some(res)}; let answer = folded(opt, b)");
}

#[test]
fn nested_join_callback_result_without_fallback() {
    joined("let opt = if {flag -> Some(a); _ -> Some(b)}; let mapped = map_option(opt, (v) -> v); let answer = case mapped {Some(v) -> v; None -> b}");
}

#[test]
fn nested_join_same_named_providers_keep_their_own_tags() {
    run_with_modules(
        &[
            ("Joins", JOINS),
            (
                "Alternates",
                r#"module provider.Alternates.
pub type Chosen[T] = {Atom["chosen"], stamp: Bool, value: T}.
pub type Skipped = Atom["absent"].
pub type Selection[T] = Skipped | Chosen[T].
pub keep_custom[T](item: Selection[T]): Selection[T] -> item.
"#,
            ),
        ],
        r#"import provider.Joins.{Chosen, keep_custom}.
import provider.Alternates.{Chosen as Stamped, keep_custom as keep_stamp}.
"#,
        |i| {
            format!(
                r#"let plain = if {{flag -> Chosen(a); _ -> Atom["skipped"]}};
    let stamped = if {{flag -> Atom["absent"]; _ -> Stamped(flag, b)}};
    let first = case keep_custom(plain) {{Chosen(v) -> v; _ -> b}};
    let second = case keep_stamp(stamped) {{Stamped(_, w) -> w; _ -> a}};
    Domains.scalar{i}(first) and Domains.scalar{i}(second)
        and first == second and first == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn nested_join_result_in_reverse_across_suspension() {
    joined("let res = if {flag -> Err(a); _ -> Ok(b)}; let _pause = Process.yield_now(); let opt = if {flag -> Some(res); _ -> None}; let answer = folded(opt, b)");
}

#[test]
fn nested_join_distinct_custom_tags_across_suspension() {
    joined("let val = if {flag -> Chosen(a); _ -> Atom[\"skipped\"]}; let kept = keep_custom(val); let _pause = Process.yield_now(); let answer = case kept {Chosen(v) -> v; _ -> b}");
}

#[test]
fn nested_join_callback_inputs_across_suspension() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let mapped = map_option(opt, (v) -> v); let _pause = Process.yield_now(); let answer = case mapped {Some(v) -> v; None -> b}");
}

#[test]
fn nested_join_case_across_suspension_consumes_both_arms() {
    joined("let res = case flag {true -> Ok(a); false -> Err(b)}; let _pause = Process.yield_now(); let answer = folded(Some(res), b)");
}

#[test]
fn nested_join_reverse_case_across_suspension_consumes_both_arms() {
    joined("let res = case flag {true -> Err(a); false -> Ok(b)}; let _pause = Process.yield_now(); let answer = folded(Some(res), b)");
}

#[test]
fn nested_join_result_across_suspension_consumes_both_arms() {
    joined("let res = if {flag -> Ok(a); _ -> Err(b)}; let _pause = Process.yield_now(); let answer = folded(Some(res), b)");
}

#[test]
fn nested_join_reverse_result_across_suspension_consumes_both_arms() {
    joined("let res = if {flag -> Err(a); _ -> Ok(b)}; let _pause = Process.yield_now(); let answer = folded(Some(res), b)");
}

/// A script-local payload constructor must not steal the implicit singleton
/// inside a provider's result, even when both are live across the same call.
#[test]
fn nested_join_local_unit_payload_preserves_the_provider_singleton() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.Result.{Ok}.
import std.io.Directory.
type Unit[T] = {Atom["other"], value: T}.
extract[T](value: Unit[T]): T -> case value {Unit(n) -> n}.
"#,
    );
    let mut assertions = String::new();
    for i in 0..super::DOMAINS.len() {
        source.push_str(&format!(
            r#"check{i}(flag: Bool): Bool ->
    let chosen = if {{flag -> Domains.left{i}(); _ -> Domains.right{i}()}};
    let boxed = Unit(chosen);
    let ready = case Directory.create_all("target") {{Ok(Unit) -> true; _ -> false}};
    let answer = extract(boxed);
    ready and Domains.scalar{i}(answer) and answer == chosen.
"#
        ));
        assertions.push_str(&format!(
            "assert(check{i}(true)); assert(check{i}(false));\n"
        ));
    }
    super::fs::write(root.join("Shadow.terls"), source + &assertions + "Unit.\n").unwrap();
    for mode in ["check", "run"] {
        super::run(root, &[mode, "Shadow.terls"], true);
    }
}

#[test]
fn nested_join_callback_inputs_in_reverse_match_order() {
    joined("let opt = if {flag -> Some(a); _ -> None}; let mapped = map_option(opt, (v) -> v); let answer = case mapped {None -> b; Some(v) -> v}");
}

#[test]
fn nested_join_success_callback_inputs_after_yield_in_reverse_order() {
    joined("let res = if {flag -> Ok(a); _ -> Err(false)}; let mapped = map_success(res, (v) -> v); let _pause = Process.yield_now(); let answer = case mapped {None -> b; Some(v) -> v}");
}

#[test]
fn declared_tags_preserve_payloads_when_constructor_names_differ() {
    declared_tag("Delivered");
}

#[test]
fn declared_tags_preserve_payloads_when_shadowing_standard_constructors() {
    declared_tag("Ok");
}

fn declared_tag(constructor: &str) {
    for tag in [r#"Atom["received"]"#, "WireTag"] {
        super::run_domains(
            &r#"pub type ReceivedTag = Atom["received"].
pub type WireTag = ReceivedTag.
pub type Delivered[T] = {ActualTag, value: T}.
pub type Empty = Atom["empty"].
pub type Response[T] = Delivered[T] | Empty.
read[T](ready: Bool, item: T): Response[T] ->
    if { ready -> Delivered(item); _ -> Empty }.
"#
            .replace("ActualTag", tag)
            .replace("Delivered", constructor),
            |i| {
                format!(
                    r#"let chosen = if {{flag -> a; _ -> b}};
    when {{
        Empty <- read(false, chosen);
        {constructor}(value) <- read(true, chosen)
    }} else {{ _ -> false }};
    Domains.scalar{i}(value) and value == chosen"#
                )
            },
        );
    }
}

fn compare_empty(expression: &str) {
    run_domains(
        r#"import std.vm.Process.
retain[T](items: List[T]): List[T] -> items.
filtered[T](items: List[T], keep: Bool): List[T] ->
    let _parked = Process.yield_now();
    [v | v <- items, keep].
"#,
        |_| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    {expression}"#
            )
        },
    );
}

#[test]
fn empty_comparison_retains_the_inferred_producers_payload() {
    compare_empty("not (retain([chosen]) == [])");
}

#[test]
fn empty_comparison_preserves_inequality_in_both_orders() {
    compare_empty("retain([chosen]) != [] and [] != retain([chosen])");
}

#[test]
fn empty_comparison_respects_an_inferred_suspending_call() {
    compare_empty("(filtered([chosen], flag) == []) == (not flag)");
}

#[test]
fn empty_comparison_respects_a_suspending_call_on_the_right() {
    compare_empty("([] == filtered([chosen], flag)) == (not flag)");
}

#[test]
fn empty_comparison_preserves_nested_element_evidence() {
    compare_empty("retain([[chosen]]) != [[]]");
}

#[test]
fn empty_comparison_distributes_matching_layouts_to_every_branch() {
    compare_empty("filtered([chosen], flag) == (if {flag -> [chosen]; _ -> []})");
}

#[test]
fn empty_comparison_distributes_matching_layouts_in_reverse_order() {
    compare_empty("(if {flag -> []; _ -> [chosen]}) == filtered([chosen], not flag)");
}
