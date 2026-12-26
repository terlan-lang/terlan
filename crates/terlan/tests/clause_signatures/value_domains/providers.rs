//! Keep the selected declaration and inferred domain through imported calls.
use super::{run_with_modules, DOMAINS};

#[test]
fn selected_generic_alias_keeps_its_provider_across_value_domains() {
    run_with_modules(
        &[
            (
                "Selected",
                "module provider.Selected.\npub convert[T](value: T): T -> value.\n",
            ),
            (
                "Other",
                "module provider.Other.\npub choose[T](value: T): Bool -> false.\n",
            ),
        ],
        "import provider.Other.\nimport provider.Selected.{convert as choose}.\n",
        |i| {
            format!(
                r#"let input = if {{ flag -> a; _ -> b }};
    let output = choose(input);
    Domains.scalar{i}(output) and output == input and not Other.choose(input)"#
            )
        },
    );
}

#[test]
fn selected_overloads_keep_their_provider_across_value_domains() {
    let mut imports = String::from("import provider.Other.\n");
    let mut other = String::from("module provider.Other.\n");
    for i in 0..DOMAINS.len() {
        imports.push_str(&format!(
            "import provider.Domains.{{scalar{i} as choose{i}}}.\n"
        ));
        other.push_str(&format!("pub choose{i}[T](value: T): Bool -> false.\n"));
    }
    run_with_modules(&[("Other", &other)], &imports, |i| {
        format!(
            r#"let input = if {{ flag -> a; _ -> b }};
    choose{i}(input) and not Other.choose{i}(input)"#
        )
    });
}

#[test]
fn selected_aliases_dispatch_between_providers_across_value_domains() {
    let mut imports = String::new();
    let mut first = String::from("import provider.Domains.{Row, Ticket, Signal}.\nimport std.vm.{Bytes, BitString}.\nimport std.core.{Option, Result, Unit}.\nmodule provider.First.\n");
    let mut second = String::from("import provider.Domains.{Other, Ticket}.\nimport std.core.{Option, Result}.\nmodule provider.Second.\n");
    for (i, (ty, other, _, _)) in DOMAINS.into_iter().enumerate() {
        first.push_str(&format!("pub first{i}(v: {ty}): Bool -> true.\n"));
        second.push_str(&format!("pub second{i}(v: {other}): Bool -> false.\n"));
        let a = format!("import provider.First.{{first{i} as choose{i}}}.\n");
        let b = format!("import provider.Second.{{second{i} as choose{i}}}.\n");
        if i % 2 == 0 {
            imports.push_str(&a);
            imports.push_str(&b);
        } else {
            imports.push_str(&b);
            imports.push_str(&a);
        }
    }
    run_with_modules(&[("First", &first), ("Second", &second)], &imports, |i| {
        format!(
            r#"let input = if {{ flag -> a; _ -> b }};
    choose{i}(input)"#
        )
    });
}

#[test]
fn same_named_records_keep_distinct_owners_across_selected_imports() {
    fn provider(name: &str, answer: bool) -> String {
        format!(
            r#"module provider.{name}.
pub struct Envelope[T] {{ value: T }}.
pub pack[T](value: T): Envelope[T] -> Envelope {{value: value}}.
pub relay[T](value: T): Envelope[T] -> pack(value).
pub shared[T](value: T): Envelope[T] -> relay(value).
pub sibling[T](value: T): Envelope[T] -> relay(value).
pub choose[T](value: Envelope[T]): Bool -> {answer}.
"#
        )
    }
    run_with_modules(
        &[("First", &provider("First",true)), ("Second", &provider("Second",false))],
        "import provider.{First, Second}.\nimport provider.First.{choose}.\nimport provider.Second.{choose}.\n",
        |_| "let input = if { flag -> a; _ -> b };\n    choose(First.pack(input)) and not choose(Second.pack(input))\n        and choose(First.shared(input)) and not choose(Second.sibling(input))\n        and First.sibling(input).value == input and Second.shared(input).value == input".into(),
    );
}

fn primary_trait(import: &str) {
    run_with_modules(
        &[
            (
                "Source",
                r#"module provider.Source.
pub trait Source[P, V, E] { (p: P) get(): V. }.
"#,
            ),
            (
                "Runner",
                &format!(
                    r#"module provider.Runner.
import {import}.
pub execute[P: Source[V, E], V, E](p: P): V -> p.get().
"#
                ),
            ),
            (
                "Stored",
                r#"module provider.Stored.
import provider.Source.
pub struct Stored[T] { item: T }.
pub constructor Stored[T] { (value: T): Stored[T] -> Stored {item: value} }.
pub impl Source[T, Bool] for Stored[T] {
    (p: Stored[T]) get(): T -> p.item.
}.
"#,
            ),
        ],
        r#"import provider.Source.
import provider.Stored.
import provider.Runner.{execute}.
struct Local[T] { item: T }.
impl Source[T, String] for Local[T] {
    (p: Local[T]) get(): T -> p.item.
}.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let stored = execute(Stored(b));
    let local = execute(Local {{item: chosen}});
    Domains.scalar{i}(stored) and stored == b and Domains.scalar{i}(local) and local == chosen"#
            )
        },
    );
}

#[test]
fn primary_trait_explicit_member_keeps_private_and_public_providers() {
    primary_trait("provider.Source.Source");
}

#[test]
fn primary_trait_grouped_member_keeps_private_and_public_providers() {
    primary_trait("provider.Source.{Source}");
}

#[test]
fn primary_trait_module_import_keeps_private_and_public_providers() {
    primary_trait("provider.Source");
}

fn trait_generator(body: &str) {
    run_with_modules(
        &[(
            "Entries",
            &format!(
                r#"module provider.Entries.
import std.vm.Process.
pub trait Entries[P, T] {{ (p: P) entries(value: T): List[T]. }}.
pub collect[P: Entries[T], T](p: P, value: T): List[T] ->
    {body}.
"#
            ),
        )],
        r#"import provider.Entries.
struct Local[T] { first: T }.
impl Entries[T] for Local[T] {
    (p: Local[T]) entries(value: T): List[T] -> [p.first, value].
}.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let values = Entries.collect(Local {{first: chosen}}, b);
    Domains.items{i}(values) and values == [chosen, b]"#
            )
        },
    );
}

#[test]
fn traversal_reads_a_direct_trait_result() {
    trait_generator("[v | v <- p.entries(value)]");
}

#[test]
fn traversal_reads_a_local_trait_result() {
    trait_generator("let values = p.entries(value); [v | v <- values]");
}

#[test]
fn traversal_reads_a_copied_trait_result() {
    trait_generator("let values = p.entries(value); let copied = values; [v | v <- copied]");
}

#[test]
fn traversal_reads_a_trait_result_after_a_suspension() {
    trait_generator(
        "let values = p.entries(value); let copied = values; let _parked = Process.yield_now(); [v | v <- copied]",
    );
}

fn bound_snapshot(body: &str) {
    run_with_modules(
        &[
            (
                "Envelope",
                r#"module provider.Envelope.
pub struct Envelope[T] { payload: T }.
pub constructor Envelope[T] { (value: T): Envelope[T] -> Envelope {payload: value} }.
pub (e: Envelope[T]) read(): T -> e.payload.
"#,
            ),
            (
                "Observe",
                r#"module provider.Observe.
import provider.Envelope.
pub trait Observe[P, T] { (p: P) observation(): Envelope[T]. }.
"#,
            ),
            (
                "Snapshot",
                r#"module provider.Snapshot.
import provider.Envelope.
pub struct Snapshot[A, B, T] { first: A, second: B, observed: Envelope[T] }.
pub constructor Snapshot[A, B, T] {
    (a: A, b: B, value: Envelope[T]): Snapshot[A, B, T] ->
        Snapshot {first: a, second: b, observed: value}
}.
pub (s: Snapshot[A, B, T]) latest(): Envelope[T] -> s.observed.
"#,
            ),
        ],
        &format!(
            r#"import provider.{{Envelope, Observe, Snapshot}}.
import std.vm.Process.
struct Local[T] {{ value: T }}.
impl Observe[T] for Local[T] {{
    (p: Local[T]) observation(): Envelope[T] -> Envelope(p.value).
}}.
capture[P: Observe[T], A, B, T](source: P, a: A, b: B): Snapshot[A, B, T] ->
    {body}.
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let record = capture(Local {{value: chosen}}, "first", flag);
    let output = record.latest().read();
    Domains.scalar{i}(output) and output == chosen and record.first == "first" and record.second == flag"#
            )
        },
    );
}

#[test]
fn bound_result_flows_into_an_imported_generic_constructor() {
    bound_snapshot("let value = source.observation(); Snapshot(a, b, value)");
}

#[test]
fn bound_result_keeps_its_nominal_owner_across_suspension() {
    bound_snapshot(
        "let value = source.observation(); let _parked = Process.yield_now(); Snapshot(a, b, value)",
    );
}

fn fixed_trait_result(layout: &str) {
    run_with_modules(
        &[(
            "Labels",
            &format!(
                r#"module provider.Labels.
pub trait Labels[P, T] {{ (p: P) labels(value: T): List[{layout}]. }}.
pub collect[P: Labels[T], T](p: P, value: T): List[{layout}] ->
    let names = p.labels(value);
    [name | name <- names].
"#
            ),
        )],
        &format!(
            r#"import provider.Labels.
struct Local[T] {{ first: T }}.
impl Labels[T] for Local[T] {{
    (p: Local[T]) labels(value: T): List[{layout}] -> ["label"].
}}.
"#
        ),
        |_| {
            String::from(
                r#"let chosen = if {flag -> a; _ -> b};
    let names = Labels.collect(Local {first: chosen}, b);
    case names { [_name] -> true; _ -> false }"#,
            )
        },
    );
}

#[test]
fn traversal_reads_a_declared_string_list() {
    fixed_trait_result("String");
}

#[test]
fn traversal_reads_a_declared_binary_list() {
    fixed_trait_result("Binary");
}

fn mixed_trait_result(layout: &str) {
    run_with_modules(
        &[(
            "Labels",
            &format!(
                r#"module provider.Labels.
pub trait Labels[P, T] {{ (p: P) labels(value: T): List[{{{layout}, T}}]. }}.
pub collect[P: Labels[T], T](p: P, value: T): List[T] ->
    let names = p.labels(value);
    [entry | {{_name, entry}} <- names].
"#
            ),
        )],
        &format!(
            r#"import provider.Labels.
struct Local[T] {{ first: T }}.
impl Labels[T] for Local[T] {{
    (p: Local[T]) labels(value: T): List[{{{layout}, T}}] -> [{{"label", value}}].
}}.
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let values = Labels.collect(Local {{first: a}}, chosen);
    Domains.items{i}(values) and values == [chosen]"#
            )
        },
    );
}

#[test]
fn traversal_reads_a_generic_payload_beside_string() {
    mixed_trait_result("String");
}

#[test]
fn traversal_reads_a_generic_payload_beside_binary() {
    mixed_trait_result("Binary");
}

#[test]
fn traversal_unwraps_a_generic_payload_beside_string() {
    run_with_modules(
        &[(
            "Labels",
            r#"module provider.Labels.
import std.core.Option.{Option, Some, None}.
pub trait Labels[P, T] { (p: P) labels(value: T): List[Option[{String, T}]]. }.
pub collect[P: Labels[T], T](p: P, value: T): List[T] ->
    let names = p.labels(value);
    [entry | Some({_name, entry}) <- names].
"#,
        )],
        r#"import provider.Labels.
import std.core.Option.{Option, Some, None}.
struct Local[T] { first: T }.
impl Labels[T] for Local[T] {
    (p: Local[T]) labels(value: T): List[Option[{String, T}]] -> [Some({"label", value})].
}.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let values = Labels.collect(Local {{first: a}}, chosen);
    Domains.items{i}(values) and values == [chosen]"#
            )
        },
    );
}

/// Explicit Dynamic admits a checked producer through a provider boundary.
/// Each path must retain the selected branch, including across suspension.
#[test]
fn imported_dynamic_returns_keep_their_checked_payloads() {
    run_with_modules(
        &[(
            "Open",
            r#"import std.vm.Process.
module provider.Open.
struct Boxed[T] { value: T }.
pub direct[T](x: T): Dynamic -> x.
pub relay[T](x: T, f: (T) -> T): Dynamic -> f(x).
pub project[T](x: T): Dynamic -> Boxed { value: x }.value.
pub delayed[T](x: T): Dynamic ->
    let _yielded = Process.yield_now();
    x.
"#,
        )],
        "import provider.Open.\nidentity[T](v: T): T -> v.\n",
        |i| {
            format!(
                r#"let chosen = if {{ flag -> a; _ -> b }};
    Domains.scalar{i}(chosen)
        and Open.direct(chosen) == chosen
        and Open.relay(chosen, identity) == chosen
        and Open.project(chosen) == chosen
        and Open.delayed(chosen) == chosen
        and forwarded{i}(flag) == chosen.
forwarded{i}(flag: Bool): Dynamic ->
    if {{flag -> first{i}(); _ -> second{i}()}}.
first{i}(): Dynamic -> Domains.left{i}().
second{i}(): Dynamic -> last{i}().
last{i}(): Dynamic -> Domains.right{i}()"#
            )
        },
    );
}

#[test]
fn overloaded_declarations_keep_their_owner_and_arity_in_either_order() {
    let family = |module: &str, reverse: bool| {
        let mut text = format!(
            r#"module provider.{module}.
pub struct First[T] {{value: T}}.
pub struct Middle[T] {{value: T}}.
pub struct Last[T] {{value: T}}.
pub first[T](v: T): First[T] -> First {{value: v}}.
pub middle[T](v: T): Middle[T] -> Middle {{value: v}}.
pub last[T](v: T): Last[T] -> Last {{value: v}}.
pub pick(key: String, ok: Bool): Bool -> key == "key" and ok.
"#
        );
        let mut rows = [
            "pub pick[T](x: First[T]): T -> x.value.\n",
            "pub pick[T](x: Middle[T]): T -> x.value.\n",
            "pub pick[T](x: Last[T]): T -> x.value.\n",
        ];
        if reverse {
            rows.reverse();
        }
        text.push_str(&rows.concat());
        text
    };
    let normal = family("Normal", false);
    let reversed = family("Reversed", true);
    run_with_modules(
        &[("Normal", &normal), ("Reversed", &reversed)],
        "import provider.{Normal, Reversed}.\n",
        |i| {
            format!(
                r#"let input = if {{flag -> a; _ -> b}};
    let first = Normal.pick(Normal.first(input));
    let middle = Reversed.pick(Reversed.middle(first));
    let result = Normal.pick(Normal.last(middle));
    Reversed.pick("key", Domains.scalar{i}(result) and result == input)"#
            )
        },
    );
}
