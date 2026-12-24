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
pub choose[T](value: Envelope[T]): Bool -> {answer}.
"#
        )
    }
    run_with_modules(
        &[("First", &provider("First",true)), ("Second", &provider("Second",false))],
        "import provider.{First, Second}.\nimport provider.First.{choose}.\nimport provider.Second.{choose}.\n",
        |_| "let input = if { flag -> a; _ -> b };\n    choose(First.pack(input)) and not choose(Second.pack(input))".into(),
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
