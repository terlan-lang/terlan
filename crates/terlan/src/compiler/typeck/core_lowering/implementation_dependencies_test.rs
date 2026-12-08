use crate::terlan_hir::{
    resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
};
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::{lower_syntax_module_output_to_core, CoreImportKind};

fn dependencies(source: &str, providers: &[&str]) -> Vec<String> {
    let interfaces = providers
        .iter()
        .map(|source| {
            let syntax = parse_module_as_syntax_output(source).expect("parse provider");
            let interface = syntax_module_output_to_interface(&syntax);
            (interface.module.clone(), interface)
        })
        .collect();
    let syntax = parse_module_as_syntax_output(source).expect("parse caller");
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    lower_syntax_module_output_to_core(&syntax, &resolved)
        .imports
        .into_iter()
        .filter(|import| import.kind == CoreImportKind::Module)
        .map(|import| import.module)
        .collect()
}

#[test]
fn qualified_calls_retain_their_visible_source_provider() {
    assert_eq!(
        dependencies(
            "module consumer. pub check(): Bool -> library.Flags.same(true, true).",
            &["module library.Flags. pub same(a: Bool, b: Bool): Bool -> a == b."],
        ),
        ["library.Flags"]
    );
}

#[test]
fn deferred_receivers_retain_only_imported_trait_providers() {
    let providers = [
        "module library.Api. pub trait Render[T] { (value: T) render(): String. }.",
        "module library.Visible. pub impl library.Api.Render[Bool] for Bool { (value: Bool) render(): String -> \"visible\". }.",
        "module library.Private. impl library.Api.Render[Bool] for Bool { (value: Bool) render(): String -> \"private\". }.",
        "module library.Denied. pub impl not library.Api.Render[Bool].",
        "module library.Unrelated. pub trait Render[T] { (value: T) render(): String. }. pub impl Render[Bool] for Bool { (value: Bool) render(): String -> \"other\". }.",
    ];
    assert_eq!(
        dependencies(
            "module consumer. import library.Api.{Render}. pub deferred[T](value: T): String -> value.render().",
            &providers,
        ),
        ["library.Api"]
    );
    assert_eq!(
        dependencies(
            "module consumer. import library.Api.{Render}. import library.Visible. pub deferred[T](value: T): String -> value.render().",
            &providers,
        ),
        ["library.Api", "library.Visible"]
    );
    assert_eq!(
        dependencies(
            "module consumer. pub deferred[T](value: T): String -> value.render().",
            &providers,
        ),
        Vec::<String>::new()
    );
}

#[test]
fn deferred_receivers_retain_declared_methods_but_not_free_functions() {
    assert_eq!(dependencies(
        "module consumer. import library.Methods. pub deferred[T](value: T): String -> value.render().",
        &[
            "module library.Methods. pub type Value = Int. pub (value: Value) render(): String -> \"method\".",
            "module library.Free. pub render(value: Bool): String -> \"free\".",
        ],
    ), ["library.Methods"]);
}

#[test]
fn concrete_local_receivers_do_not_retain_unrelated_trait_providers() {
    assert_eq!(
        dependencies(
            concat!(
                "module library.Reachable. ",
                "import library.Api.{Validate}. ",
                "pub struct Reachable implements Validate[Reachable] { value: Int }. ",
                "pub (value: Reachable) validate(): Bool -> value.value > 0. ",
                "pub check(value: Reachable): Bool -> value.validate().",
            ),
            &[
                "module library.Api. pub trait Validate[T] { (value: T) validate(): Bool. }.",
                concat!(
                    "module library.Unused. ",
                    "import library.Api.{Validate}. ",
                    "pub struct Unused implements Validate[Unused] { value: Int }. ",
                    "pub (value: Unused) validate(): Bool -> value.value > 0.",
                ),
            ],
        ),
        ["library.Api"]
    );
}

#[test]
fn imported_type_exposes_its_receiver_without_retaining_other_providers() {
    assert_eq!(
        dependencies(
            concat!(
                "module consumer. ",
                "import library.Visible.{Value}. ",
                "pub check(value: Value): Bool -> value.validate().",
            ),
            &[
                "module library.Api. pub trait Validate[T] { (value: T) validate(): Bool. }.",
                concat!(
                    "module library.Visible. ",
                    "import library.Api.{Validate}. ",
                    "pub struct Value implements Validate[Value] { number: Int }. ",
                    "pub (value: Value) validate(): Bool -> value.number > 0.",
                ),
                concat!(
                    "module library.Unused. ",
                    "import library.Api.{Validate}. ",
                    "pub struct Other implements Validate[Other] { number: Int }. ",
                    "pub (value: Other) validate(): Bool -> value.number > 0.",
                ),
            ],
        ),
        ["library.Visible"]
    );
}

#[test]
fn deferred_receivers_do_not_import_unrelated_target_specific_methods() {
    assert_eq!(dependencies(
        "module consumer. import std.collections.List. pub count[T](values: List[T]): Int -> values.length().",
        &[
            "module std.collections.List. pub (values: List[T]) length(): Int -> 0.",
            "module std.js.Array. pub opaque type Array[T]. pub (values: Array[T]) length(): Int -> 0.",
        ],
    ), ["std.collections.List"]);
}
