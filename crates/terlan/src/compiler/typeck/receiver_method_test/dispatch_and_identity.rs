use super::*;

/// Verifies receiver-method dispatch metadata preserves mutability.
///
/// Inputs:
/// - A syntax-output module containing one mutable receiver method and one
///   immutable receiver method for the same receiver type.
///
/// Output:
/// - Test passes when the dispatch table marks only the command-style
///   mutable method as `receiver_mutable`.
///
/// Transformation:
/// - Builds receiver dispatch signatures from parsed syntax output and
///   checks the compiler-owned metadata that later rebinding lowering will
///   consume.
#[test]
pub(super) fn syntax_output_receiver_dispatch_signatures_preserve_mutable_marker() {
    let module = parse_module_as_syntax_output(
        "\
module receiver_dispatch_mutability_metadata.\n\
\n\
pub struct Map {\n\
    size: Int\n\
}.\n\
\n\
pub (mut map: Map) put(): Unit ->\n\
    Unit.\n\
\n\
pub (map: Map) size(): Int ->\n\
    map.size.\n\
",
    )
    .expect("parse receiver dispatch mutability fixture");

    let mut alias_names = HashSet::new();
    alias_names.insert("Map".to_string());
    alias_names.insert("Unit".to_string());
    let signatures = collect_syntax_receiver_method_dispatch_signatures(
        &module,
        &alias_names,
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
    );

    let put = signatures
        .get(&("put".to_string(), 0))
        .and_then(|methods| methods.first())
        .expect("mutable put dispatch signature");
    assert!(put.receiver_mutable);
    assert_eq!(pretty_type(&put.receiver_type), "Map");
    assert_eq!(pretty_type(&put.scheme.ret), "Unit");

    let size = signatures
        .get(&("size".to_string(), 0))
        .and_then(|methods| methods.first())
        .expect("immutable size dispatch signature");
    assert!(!size.receiver_mutable);
    assert_eq!(pretty_type(&size.receiver_type), "Map");
    assert_eq!(pretty_type(&size.scheme.ret), "Int");
}

/// Verifies generic set receiver calls preserve non-string element types.
///
/// Inputs:
/// - A source module importing `std.collections.Set` as a bare module.
/// - A `Set()` binding followed by `add(1)` and `contains(1)`
///   receiver calls.
///
/// Output:
/// - Test passes when formal syntax-output typechecking accepts `Set[Int]`
///   usage without routing `contains` through string receiver inference.
///
/// Transformation:
/// - Resolves the bare `Set` import through checked-in std summaries,
///   infers the generic `Set[T]` constructor return, then unifies `T` with
///   `Int` through receiver-method dispatch.
#[test]
pub(super) fn syntax_output_accepts_std_set_int_receiver_methods() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "\
module collection_simple.SetTest.\n\
\n\
import std.collections.Set.\n\
\n\
pub add_int(): Bool ->\n\
    let values = Set();\n\
    values.add(1);\n\
    values.contains(1).\n\
",
        "std/collections/Set.terl",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies imported generic map factory results dispatch receiver methods.
///
/// Inputs:
/// - A source module importing `std.collections.List` and `std.collections.Map`.
/// - A list of tuple entries converted through `to_map`, followed by a
///   `size()` receiver-method call.
///
/// Output:
/// - Test passes when formal syntax-output typechecking accepts the map
///   receiver call.
///
/// Transformation:
/// - Exercises receiver-method dispatch after a prior generic constructor call
///   has populated the substitution table, proving imported receiver
///   candidates freshen their receiver type together with method parameters.
#[test]
pub(super) fn syntax_output_accepts_std_map_from_entries_receiver_methods() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "\
module collection_simple.MapTest.\n\
\n\
import std.collections.List.\n\
import std.collections.Map.\n\
import std.collections.Map.{ToMap}.\n\
\n\
pub map_size(): Int ->\n\
    let entries = List({\"alice\", 1});\n\
    let users = entries.to_map();\n\
    users.size().\n\
",
        "std/collections/Map.terl",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies imported higher-order context selects the receiver's provider.
///
/// `Gen` and `Result` both expose a generic `map` receiver. The callback
/// parameter is unannotated, so the selected imported `for_all` signature must
/// propagate `Result[Int, Int]` before receiver dispatch considers candidates.
#[test]
pub(super) fn imported_callback_context_disambiguates_generic_receiver_methods() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "\
module receiver_contextual_imported_callback.\n\
\n\
import std.core.Result.{Err, Ok}.\n\
import std.test.Gen.{elements, for_all, result_of}.\n\
\n\
import type std.core.Result.\n\
\n\
pub mapped_results_keep_provider_identity(): Bool ->\n\
    for_all(\n\
        result_of(elements([1, 2]), elements([3, 4])),\n\
        (value) ->\n\
            case value {\n\
                Ok(_) -> value.map((item) -> item).is_ok();\n\
                Err(_) -> value.map((item) -> item).is_err()\n\
            },\n\
    ).\n\
",
        "std/test/Gen.terl",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies an imported receiver generic wins over an unrelated global type
/// with the same short name.
///
/// Inputs:
/// - `std.vm.NativeBridge`, whose receiver parameter is named `Resource`.
/// - The complete std interface graph, which also contains the concrete
///   `std.sync.Resource` type.
///
/// Output:
/// - Test passes when `NativeBridge[Binary]` accepts the generic `call`
///   receiver method.
///
/// Transformation:
/// - Exercises interface parsing and receiver dispatch with the colliding
///   `Resource` spelling, then links command and reply inference through
///   `Result.with_default`.
#[test]
pub(super) fn syntax_output_accepts_imported_receiver_generic_despite_global_type_name_collision() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "\
module native_bridge_receiver_generic.\n\
\n\
import std.vm.NativeBridge.\n\
import std.vm.NativeBridge.{NativeTransfer}.\n\
import std.core.Result.\n\
\n\
pub call_bridge(bridge: NativeBridge[String]): String ->\n\
    Result.with_default(bridge.call(\"ping\"), \"failed\").\n\
",
        "std/vm/NativeBridge.terl",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies fluent receiver dispatch infers each receiver subtree once.
///
/// A sufficiently long chain makes repeated primitive/local/trait receiver
/// inference exponential, so this correctness fixture also guards the shared
/// receiver-type handoff used by builder-style APIs.
#[test]
pub(super) fn syntax_output_accepts_long_local_receiver_chain() {
    let diagnostics = check_syntax_output(
        "\
module receiver_dispatch_chain.\n\
\n\
pub struct Builder {\n\
    value: Int\n\
}.\n\
\n\
pub (builder: Builder) keep(): Builder ->\n\
    builder.\n\
\n\
pub value(builder: Builder): Int ->\n\
    builder.keep().keep().keep().keep().keep().keep().keep().keep().keep().keep()\n\
        .keep().keep().keep().keep().keep().keep().keep().keep().keep().keep().value.\n\
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

#[test]
pub(super) fn syntax_output_rejects_duplicate_receiver_method_identity_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module receiver_dispatch_duplicate.\n\
\n\
pub struct User {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) display_name(): String ->\n\
    user.name.\n\
\n\
pub (user: User) display_name(): String ->\n\
    user.name.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("duplicate receiver method `display_name` for `User` / 0")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_rejects_receiver_methods_for_imported_owner_on_formal_path() {
    let diagnostics = check_syntax_output_with_interface(
        "\
module receiver_dispatch_imported_owner.\n\
import users.{User}.\n\
\n\
pub (user: User) display_name(): String ->\n\
    \"external\".\n\
",
        "\
module users.\n\
pub struct User {\n\
    name: String\n\
}.\n\
",
    );

    assert!(
            diagnostics.iter().any(|diag| diag.message.contains(
                "receiver method `display_name` for `User` must be declared in the defining module of `User`"
            )),
            "diagnostics: {:?}",
            diagnostics
        );
}

#[test]
pub(super) fn primitive_defining_modules_may_declare_receiver_methods() {
    for (module, primitive) in [
        ("std.core.Atom", "Atom"),
        ("std.core.Bool", "Bool"),
        ("std.core.Int", "Int"),
        ("std.core.Float", "Float"),
        ("std.core.String", "String"),
        ("std.core.Unit", "Unit"),
    ] {
        let source = format!(
            "module {module}.\n\npub (value: {primitive}) identity(): {primitive} -> value.\n"
        );
        let diagnostics = check_syntax_output(&source);
        assert!(diagnostics.is_empty(), "{module}: {diagnostics:?}");
    }
}
