use crate::terlan_hir::{
    resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
};
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::{
    lower_syntax_module_output_to_core, type_check_syntax_module_output, CoreExpr, CoreImportKind,
    CoreModule,
};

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

fn checked_core(source: &str, providers: &[&str]) -> CoreModule {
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
    let (diagnostics, receiver_calls) =
        crate::terlan_typeck::checked_receiver_calls::capture(|| {
            type_check_syntax_module_output(&syntax, &resolved)
        });
    assert!(diagnostics.is_empty(), "type diagnostics: {diagnostics:?}");
    receiver_calls.lower(|| lower_syntax_module_output_to_core(&syntax, &resolved))
}

#[test]
fn floating_arithmetic_selects_the_float_receiver_provider() {
    for operator in ["+", "-", "*", "/"] {
        let source = format!(
            "module consumer. import numeric.IntOps. import numeric.FloatOps. \
             pub check(left: Float, right: Float): Float -> (left {operator} right).abs()."
        );
        let core = checked_core(
            &source,
            &[
                "module numeric.IntOps. pub (value: Int) abs(): Int -> value.",
                "module numeric.FloatOps. pub (value: Float) abs(): Float -> value.",
            ],
        );
        let body = &core
            .functions
            .iter()
            .find(|function| function.name == "check")
            .expect("check function")
            .clauses[0]
            .body
            .core_expr;
        assert!(
            matches!(body, Some(CoreExpr::RemoteCall { module, function, .. })
            if module == "numeric.FloatOps" && function == "abs"),
            "{body:?}"
        );
    }
}

#[test]
fn qualified_type_aliases_retain_only_their_source_provider() {
    assert_eq!(
        dependencies(
            "module consumer. type Local = dep.Value. pub main(): Local -> 7.",
            &[
                "module dep. pub type Value = Int.",
                "module unused. pub type Value = String.",
            ],
        ),
        ["dep"]
    );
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
fn checked_trait_receivers_retain_only_the_selected_provider() {
    let core = checked_core(
        "module consumer. pub check(value: Bool): String -> value.render().",
        &[
            "module library.Api. pub trait Render[T] { (value: T) render(): String. }.",
            "module library.Selected. pub impl library.Api.Render[Bool] for Bool { (value: Bool) render(): String -> \"selected\". }.",
            "module library.Unused. pub impl library.Api.Render[Int] for Int { (value: Int) render(): String -> \"unused\". }.",
        ],
    );
    assert_eq!(
        core.imports
            .iter()
            .filter(|import| import.kind == CoreImportKind::Module)
            .map(|import| import.module.as_str())
            .collect::<Vec<_>>(),
        ["library.Selected"]
    );
    let body = &core
        .functions
        .iter()
        .find(|function| function.name == "check")
        .expect("check function")
        .clauses[0]
        .body
        .core_expr;
    assert!(matches!(
        body,
        Some(CoreExpr::RemoteCall { module, function, .. })
            if module == "library.Api.Render[Bool]" && function == "render"
    ));
}

#[test]
fn default_module_trait_import_keeps_canonical_nominal_dispatch_identity() {
    let core = checked_core(
        concat!(
            "module library.Reachable. ",
            "import library.Validate. ",
            "pub struct Reachable { value: Int }. ",
            "pub impl Validate[Reachable] for Reachable { ",
            "(value: Reachable) validate(): Bool -> value.value > 0. ",
            "}. ",
            "pub check(value: Reachable): Bool -> value.validate().",
        ),
        &["module library.Validate. pub trait Validate[T] { (value: T) validate(): Bool. }."],
    );
    let body = &core
        .functions
        .iter()
        .find(|function| function.name == "check")
        .expect("check function")
        .clauses[0]
        .body
        .core_expr;

    assert!(matches!(
        body,
        Some(CoreExpr::RemoteCall { module, function, .. })
            if module == "library.Validate[Named(library.Reachable)]"
                && function == "validate"
    ));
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
