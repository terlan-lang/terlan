use super::*;
use crate::terlan_hir::{
    resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
};
use crate::terlan_syntax::{
    parse_interface_module_as_syntax_output, parse_module_as_syntax_output,
};

#[test]
fn callback_parameters_are_checked_against_generic_call_arguments() {
    let provider = parse_interface_module_as_syntax_output(
        r#"
module fixture.callbacks.
pub type Wrapper[A] = {Atom["wrapped"], A}.
pub (value: Wrapper[A]) map[A, B](transform: (A) -> B): Wrapper[B].
"#,
    )
    .expect("parse callback interface");
    let interfaces = HashMap::from([(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    )]);

    for (callee, call) in [
        ("selected import", "map(value, (apply) -> apply(argument))"),
        (
            "qualified call",
            "Callbacks.map(value, (apply) -> apply(argument))",
        ),
        ("receiver call", "value.map((apply) -> apply(argument))"),
        (
            "local call",
            "local_map(transform = (apply) -> apply(argument), value = value)",
        ),
    ] {
        for (argument_type, expected_error) in [("String", false), ("Int", true)] {
            let source = format!(
                r#"
module callback_consumer.
import fixture.callbacks as Callbacks.
import fixture.callbacks.{{map}}.
import fixture.callbacks.{{Wrapper}}.

local_map[A, B](value: Wrapper[A], transform: (A) -> B): Wrapper[B] ->
    Callbacks.map(value, transform).

pub run(value: Wrapper[(String) -> Bool], argument: {argument_type}): Wrapper[Bool] ->
    {call}.
"#
            );
            let consumer = parse_module_as_syntax_output(&source).expect("parse callback consumer");
            let resolved =
                resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
            let diagnostics = type_check_syntax_module_output(&consumer, &resolved);
            if expected_error {
                assert!(
                    diagnostics
                        .iter()
                        .any(|diagnostic| diagnostic.message == "expected Binary found Int"),
                    "{callee}: {diagnostics:#?}"
                );
            } else {
                assert!(diagnostics.is_empty(), "{callee}: {diagnostics:#?}");
            }
        }
    }
}

/// Verifies checked std summaries expose `std.core.Option.compare` correctly.
///
/// Inputs:
/// - A consumer fixture resolved against the exact checked-in std interface
///   closure used by its qualified calls.
///
/// Output:
/// - Test passes when `std.core.Option.compare` typechecks as returning an
///   ordering atom domain instead of the contained option value type.
///
/// Transformation:
/// - Loads the checked-in Option dependency closure, resolves a consumer
///   module against it, and typechecks a release-style assertion using
///   `Option.compare(None, Some(1), compare_int)`.
#[test]
fn syntax_output_std_option_compare_summary_preserves_comparison_return_type() {
    let interface_scope = parse_module_as_syntax_output(
        "module option_summary_scope.\n\nimport std.core.Option.\nimport std.core.Ordering.\nimport std.core.Int.\nimport std.test.Test.\n\npub main(): Int -> 1.\n",
    )
    .expect("parse option summary interface scope");
    let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&interface_scope);
    let option_compare_return = interfaces
        .get("std.core.Option")
        .and_then(|interface| interface.functions.get(&("compare".to_string(), 3)))
        .map(|signature| signature.return_type.as_str());
    let option_function_keys = interfaces
        .get("std.core.Option")
        .map(|interface| {
            let mut keys = interface.functions.keys().cloned().collect::<Vec<_>>();
            keys.sort();
            keys
        })
        .unwrap_or_default();
    let mut interface_keys = interfaces.keys().cloned().collect::<Vec<_>>();
    interface_keys.sort();
    assert_eq!(
        option_compare_return,
        Some("std.core.Ordering.Comparison"),
        "loaded interfaces: {:?}; loaded std.core.Option function keys: {:?}",
        interface_keys,
        option_function_keys
    );
    let option_interface = interfaces.get("std.core.Option").expect("option interface");
    let compare_signature = option_interface
        .functions
        .get(&("compare".to_string(), 3))
        .expect("compare signature");
    let mut global_aliases = HashMap::new();
    for interface in interfaces.values() {
        for (name, alias) in interface_type_aliases(interface) {
            global_aliases.insert(format!("{}.{}", interface.module, name), alias);
        }
    }
    let compare_scheme =
        parse_interface_signature(compare_signature, option_interface, &global_aliases)
            .expect("parse compare scheme");
    assert!(
        matches!(compare_scheme.ret, Type::Union(ref items) if items.len() == 3),
        "compare scheme: {:?}",
        compare_scheme
    );
    let mut trial_subst = HashMap::new();
    let empty_fns = HashMap::new();
    let empty_signatures = HashMap::new();
    let empty_module_aliases = HashMap::new();
    let empty_file_imports = HashMap::new();
    let empty_markdown_imports = HashMap::new();
    let empty_function_imports = Default::default();
    let empty_imported_type_names = HashMap::new();
    let empty_constructor_aliases = HashMap::new();
    let empty_constructors = HashMap::new();
    let empty_templates = HashMap::new();
    let empty_struct_fields = HashMap::new();
    let empty_struct_schemes = HashMap::new();
    let empty_struct_field_visibility = HashMap::new();
    let empty_receiver_methods = HashMap::new();
    let empty_trait_method_calls = HashMap::new();
    let empty_trait_bound_impls = HashMap::new();
    let empty_negative_trait_impls = HashMap::new();
    let empty_trait_signatures = HashMap::new();
    let empty_alias_names = HashSet::new();
    let trial_trait_cache = RefCell::new(TraitLookupCache::default());
    let next_inference_var = std::cell::Cell::new(0);
    let trial_ctx = ExprInferContext {
        fresh_type_var_floor: 0,
        next_inference_var: &next_inference_var,
        current_module: "",
        local_valued_unions: &HashMap::new(),
        sql_verifier: None,
        database_schema: None,
        call_arities: &Default::default(),
        local_fns: &empty_fns,
        signatures: &empty_signatures,
        contracts: &crate::compiler::typeck::imported_contracts::Contracts::new(
            &interfaces,
            &global_aliases,
        ),
        interface_map: &interfaces,
        module_aliases: &empty_module_aliases,
        file_imports: &empty_file_imports,
        markdown_imports: &empty_markdown_imports,
        function_imports: &empty_function_imports,
        imported_type_names: &empty_imported_type_names,
        imported_traits: &HashMap::new(),
        constructor_aliases: &empty_constructor_aliases,
        opaque_representations: &HashMap::new(),
        constructors: &empty_constructors,
        templates: &empty_templates,
        aliases: &global_aliases,
        struct_fields: &empty_struct_fields,
        struct_schemes: &empty_struct_schemes,
        struct_field_visibility: &empty_struct_field_visibility,
        receiver_methods: &empty_receiver_methods,
        trait_method_calls: &empty_trait_method_calls,
        trait_bound_impl_type_args: &empty_trait_bound_impls,
        negative_trait_impl_type_args: &empty_negative_trait_impls,
        trait_signatures: &empty_trait_signatures,
        alias_names: &empty_alias_names,
        current_bounds: &[],
        current_type_parameters: &HashMap::new(),
        rigid_type_parameters: &HashMap::new(),
        command_body: None,
        argument_sources: None,
        current_constructor_target: None,
        trait_lookup_cache: &trial_trait_cache,
        effectful_calls: EffectfulCallFacts::default(),
    };
    let trial_result = infer_function_with_bounds(
        &compare_scheme,
        Some("compare"),
        &[
            Type::LiteralAtom("none".to_string()),
            Type::Tuple(vec![
                Type::LiteralAtom("some".to_string()),
                Type::LiteralInt(1),
            ]),
            Type::Function {
                params: vec![Type::Int, Type::Int],
                ret: Box::new(compare_scheme.ret.clone()),
            },
        ],
        &trial_ctx,
        &mut trial_subst,
    )
    .expect("trial compare inference");
    assert!(
        matches!(trial_result, Type::Union(ref items) if items.len() == 3),
        "trial result: {:?}",
        trial_result
    );
    let module = parse_module_as_syntax_output(
        "\
module option_summary_consumer.\n\
import std.core.Option.{None, Some}.\n\
import std.core.Ordering.{Lt}.\n\
import std.core.Ordering.Comparison.\n\
pub compare_int(left: Int, right: Int): Comparison ->\n\
    std.core.Int.compare(left, right).\n\
pub direct(): Comparison ->\n\
    std.core.Option.compare(None, Some(1), compare_int).\n\
pub demo(): Bool ->\n\
    std.test.Test.assert_equal(Lt, std.core.Option.compare(None, Some(1), compare_int)).\n\
",
    )
    .unwrap_or_else(|err| panic!("failed to parse summary consumer fixture: {:?}", err));
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&module, &resolved);

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
fn syntax_output_imported_constructor_alias_calls_are_valid_on_formal_path() {
    let interface_source = "\
module option.\n\
pub constructor Some {\n\
    (value: Dynamic): Dynamic -> {Atom[\"some\"], value}\n\
}.\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module option_consumer.\n\
import option.{Some}.\n\
pub make(value: Dynamic): Dynamic ->\n\
    Some(value).\n\
",
        interface_source,
    );
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
fn syntax_output_dotted_remote_calls_are_checked_against_interfaces_on_formal_path() {
    let interface_source = "\
module lib.Math.\n\
pub inc(value: Int): Int.\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module math_consumer.\n\
import lib.Math.\n\
pub demo(): Int ->\n\
    Math.inc(1).\n\
",
        interface_source,
    );
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
fn syntax_output_dotted_remote_calls_report_argument_mismatches_on_formal_path() {
    let interface_source = "\
module lib.Math.\n\
pub inc(value: Int): Int.\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module math_consumer.\n\
import lib.Math.\n\
pub demo(): Int ->\n\
    Math.inc(\"bad\").\n\
",
        interface_source,
    );
    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("expected Int found Binary")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies selected function imports are checked against provider signatures.
///
/// Inputs:
/// - A provider interface declaring `println(value: String): Unit`.
/// - A consumer module importing `println` by local name and calling it
///   with an `Int`.
///
/// Output:
/// - Test passes when the syntax-output typechecker reports an argument
///   mismatch for the selected import.
///
/// Transformation:
/// - Resolves the selected import through the provider interface and reuses
///   ordinary function scheme inference for the local call.
#[test]
fn syntax_output_selected_function_imports_report_argument_mismatches() {
    let interface_source = "\
module console.\n\
pub println(value: String): Unit.\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module console_consumer.\n\
import console.{println}.\n\
pub demo(): Unit ->\n\
    println(1).\n\
",
        interface_source,
    );
    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("expected Binary found 1")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies wildcard imports expose public provider functions as local calls.
///
/// Inputs:
/// - A provider interface with one public module-level function.
/// - A consumer using `import math.Tools.{*}.` and calling the function by
///   local name.
///
/// Output:
/// - Test passes when the local call typechecks through the provider
///   interface.
///
/// Transformation:
/// - Expands the wildcard into selected function imports during import-map
///   construction and reuses normal imported-function inference.
#[test]
fn syntax_output_wildcard_function_imports_typecheck_local_calls() {
    let interface_source = "\
module math.Tools.\n\
pub inc(value: Int): Int.\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module wildcard_function_consumer.\n\
import math.Tools.{*}.\n\
pub demo(): Int ->\n\
    inc(1).\n\
",
        interface_source,
    );
    assert!(
        diagnostics.is_empty(),
        "unexpected wildcard function import diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies collapsed uppercase imports expose module aliases.
///
/// Inputs:
/// - A provider interface under `std.collections.List`.
/// - A consumer using `import std.collections.{List}.` and calling
///   `List.new()`.
///
/// Output:
/// - Test passes when the selected uppercase import binds `List` as a module
///   alias for remote-call typechecking.
///
/// Transformation:
/// - Expands braced uppercase import items into the same module alias map used
///   by bare imports such as `import std.collections.List.`.
#[test]
fn syntax_output_collapsed_uppercase_imports_typecheck_module_alias_calls() {
    let interface_source = "\
module std.collections.List.\n\
pub type List[T] = Dynamic.\n\
pub new[T](): List[T].\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module collapsed_module_alias_consumer.\n\
import std.collections.{List}.\n\
pub demo(): List[Int] ->\n\
    List.new().\n\
",
        interface_source,
    );
    assert!(
        diagnostics.is_empty(),
        "unexpected collapsed module alias diagnostics: {:?}",
        diagnostics
    );
}

/// Importing a type admits its provider's qualified static operations without
/// turning those operations into unqualified function imports.
#[test]
fn type_import_exposes_only_the_provider_operation_namespace() {
    let interface_source = "\
module fixture.Contract.\n\
pub type Contract = Int.\n\
pub answer(): Contract.\n\
";
    let qualified = check_syntax_output_with_interface(
        "\
module type_import_static_operation.\n\
import fixture.Contract.\n\
pub demo(): Int -> Contract.answer().\n\
",
        interface_source,
    );
    assert!(qualified.is_empty(), "diagnostics: {qualified:?}");

    let provider =
        parse_interface_module_as_syntax_output(interface_source).expect("type provider interface");
    let unqualified = parse_module_as_syntax_output(
        "\
module type_import_unqualified_operation.\n\
import fixture.Contract.\n\
pub demo(): Int -> answer().\n\
",
    )
    .expect("type-only consumer");
    let interfaces = HashMap::from([(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    )]);
    assert!(!collect_syntax_import_maps(&unqualified, &interfaces)
        .function_imports
        .by_name
        .contains_key("answer"));
}

#[test]
fn imported_member_type_does_not_shadow_same_provider_trait() {
    let provider = parse_interface_module_as_syntax_output(
        "module fixture.Ordering.\n\
         pub type Comparison = Int.\n\
         pub trait Ordering[T] { compare(left: T, right: T): Comparison. }.\n",
    )
    .expect("ordering provider interface");
    let consumer = parse_module_as_syntax_output(
        "module fixture.Consumer.\n\
         import fixture.Ordering.{Ordering}.\n\
         import fixture.Ordering.Comparison.\n\
         pub compare[T: Ordering](left: T, right: T): Comparison ->\n\
             Ordering.compare(left, right).\n",
    )
    .expect("ordering consumer");
    let interfaces = HashMap::from([(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    )]);
    let imports = collect_syntax_import_maps(&consumer, &interfaces);

    assert!(
        !imports.module_aliases.contains_key("Ordering"),
        "{imports:?}"
    );
    assert_eq!(
        imports.module_aliases.get("Comparison").map(String::as_str),
        Some("fixture.Ordering")
    );
}

#[test]
fn imported_member_type_does_not_shadow_explicit_module() {
    let response = parse_interface_module_as_syntax_output(
        "module fixture.Response.\n\
         pub type Response = Int.\n\
         pub text(body: String): Response.\n",
    )
    .expect("response interface");
    let alternate = parse_interface_module_as_syntax_output(
        "module alternate.Response.\n\
         pub type Response = Int.\n\
         pub text(body: String): Response.\n",
    )
    .expect("alternate response interface");
    let consumer = parse_module_as_syntax_output(
        "module fixture.Consumer.\n\
         import fixture.Response.\n\
         import alternate.Response.{Response}.\n\
         pub demo(): Response -> Response.text(\"body\").\n",
    )
    .expect("response consumer");
    let interfaces = HashMap::from([
        (
            response.module_name.clone(),
            syntax_module_output_to_interface(&response),
        ),
        (
            alternate.module_name.clone(),
            syntax_module_output_to_interface(&alternate),
        ),
    ]);
    let imports = collect_syntax_import_maps(&consumer, &interfaces);

    assert_eq!(
        imports.module_aliases.get("Response").map(String::as_str),
        Some("fixture.Response")
    );
}

#[test]
fn nested_imported_union_qualifies_valued_union_payloads() {
    let inner = parse_interface_module_as_syntax_output(
        "module fixture.InnerFailure.\n\
         pub type Stage: Int = READ = 0 | WRITE = 1.\n\
         pub type FailureTag.\n\
         pub type Failure = {FailureTag, Stage}.\n",
    )
    .expect("inner failure interface");
    let middle = parse_interface_module_as_syntax_output(
        "module fixture.MiddleFailure.\n\
         import fixture.InnerFailure.{Failure}.\n\
         pub type MiddleTag.\n\
         pub type MiddleFailure = {MiddleTag, Failure}.\n\
         pub (failure: MiddleFailure) stage(): String.\n",
    )
    .expect("middle failure interface");
    let consumer = parse_module_as_syntax_output(
        "module fixture.NestedFailureConsumer.\n\
         import fixture.MiddleFailure.{stage}.\n\
         import fixture.MiddleFailure.{MiddleFailure}.\n\
         pub render(failure: MiddleFailure): String -> failure.stage().\n",
    )
    .expect("nested failure consumer");
    let interfaces = HashMap::from([
        (
            inner.module_name.clone(),
            syntax_module_output_to_interface(&inner),
        ),
        (
            middle.module_name.clone(),
            syntax_module_output_to_interface(&middle),
        ),
    ]);
    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
}

#[test]
fn module_with_same_named_trait_keeps_ordinary_functions_importable() {
    let interface = "module fixture.Callable.\n\
        pub trait Callable[Value] {}.\n\
        pub convert(value: Int): Int.\n";
    for (import, alias) in [
        ("import fixture.{Callable}.", "Callable"),
        ("import fixture.Callable as Functions.", "Functions"),
    ] {
        let source = format!(
            "module mixed_trait_module.\n{import}\npub value(): Int -> {alias}.convert(42).\n"
        );
        let diagnostics = check_syntax_output_with_interface(&source, interface);
        assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
    }
}

/// A collapsed trait import must dispatch through the actual collection owner.
#[test]
fn syntax_output_collapsed_uppercase_trait_imports_keep_trait_calls() {
    let list = "module std.collections.List.\npub opaque type List[T].";
    let provider = r#"
module std.collections.Enumerable.
import std.collections.List.
pub trait Enumerable[C[_]] {
    (collection: C[T]) each[T](cb: (T) -> Unit): Unit.
}.
private_helper(value: Int): Int.
pub impl Enumerable for std.collections.List {
    (collection: List[T]) each(cb: (T) -> Unit): Unit.
}.
"#;
    let consumer = r#"
module collapsed_trait_import_consumer.
import std.collections.{Enumerable}.
import std.collections.List.
pub value(collection: List[Int]): Unit ->
    collection.each((_value) -> Unit).
"#;
    let diagnostics = check_syntax_output_with_interfaces(consumer, &[list, provider]);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    // Distinct local declarations used to pass by being parsed as intrinsic lists.
    for declaration in [
        "pub type List[T] = Dynamic.",
        "pub struct List[T] {value: T}.",
    ] {
        let local_provider = provider
            .replace("import std.collections.List.", declaration)
            .replace("for std.collections.List", "for List");
        let local_consumer = consumer.replace("import std.collections.List.", declaration);
        let diagnostics = check_syntax_output_with_interface(&local_consumer, &local_provider);
        assert!(
            diagnostics.iter().any(|diagnostic| diagnostic
                .message
                .contains("no impl for trait method Enumerable.each")),
            "{declaration}: {diagnostics:?}"
        );
    }
}

/// Verifies selected imported function defaults participate in typechecking.
///
/// Inputs:
/// - A provider interface declaring a function with two trailing defaults.
/// - A consumer importing that function and omitting the middle defaulted
///   parameter while supplying the final parameter by name.
///
/// Output:
/// - Test passes when the selected import typechecks as a full-arity call
///   after defaulted parameter completion.
///
/// Transformation:
/// - Resolves the selected import through the provider interface, validates
///   named arguments against provider parameter names, and completes omitted
///   defaulted slots before ordinary overload inference.
#[test]
fn syntax_output_selected_function_imports_accept_omitted_defaults() {
    let interface_source = "\
module text_tools.\n\
pub decorate(first: String, middle: String = \".\", last: String = \"!\"): String.\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module text_tools_consumer.\n\
import text_tools.{decorate}.\n\
pub demo(): String ->\n\
    decorate(first = \"A\", last = \"?\").\n\
",
        interface_source,
    );
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported valued-union defaults preserve one nominal identity.
///
/// Inputs:
/// - A provider interface exporting a represented valued union and a function
///   whose trailing parameter defaults to one of its arms.
/// - A consumer importing both declarations and calling the function with the
///   omitted default and with another qualified arm.
///
/// Output:
/// - Both calls typecheck without a same-name nominal mismatch.
///
/// Transformation:
/// - Resolves parameter annotations, default metadata, and qualified arm
///   constants through the same provider-owned type identity.
#[test]
fn syntax_output_imported_valued_union_default_preserves_nominal_identity() {
    let interface_source = "\
module layout_provider.\n\
pub type MemoryOrder: Int = C = 0 | FORTRAN = 1.\n\
pub eye(size: Int, order: MemoryOrder = MemoryOrder.C): Int.\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module layout_consumer.\n\
import layout_provider.{MemoryOrder, eye}.\n\
pub defaults(): Int -> eye(3).\n\
pub explicit(): Int -> eye(3, order = MemoryOrder.FORTRAN).\n\
",
        interface_source,
    );
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies selected imported defaults do not hide missing required params.
///
/// Inputs:
/// - A provider interface declaring one required parameter and one default.
/// - A consumer call that supplies only the defaulted parameter by name.
///
/// Output:
/// - Test passes when typechecking reports the missing required argument.
///
/// Transformation:
/// - Computes supplied provider parameter slots and rejects required slots that
///   do not have defaults in the imported interface signature.
#[test]
fn syntax_output_selected_function_imports_reject_omitted_required_argument() {
    let interface_source = "\
module text_tools.\n\
pub decorate(first: String, suffix: String = \"!\"): String.\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module text_tools_consumer.\n\
import text_tools.{decorate}.\n\
pub demo(): String ->\n\
    decorate(suffix = \"?\").\n\
",
        interface_source,
    );
    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("missing required argument `first` for call to `decorate`")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies selected import diagnostics suggest the loaded primitive module.
///
/// Inputs:
/// - A loaded `std.core.Int` interface exporting `to_string`.
/// - A consumer that mistakenly imports `std.io.Int.{to_string}`.
///
/// Output:
/// - Test passes when the diagnostic names the missing module and suggests
///   the available core import path.
///
/// Transformation:
/// - Resolves a selected import whose provider interface is absent, searches
///   loaded interfaces for the selected function, and emits a deterministic
///   import suggestion.
#[test]
fn syntax_output_selected_function_imports_suggest_loaded_provider_module() {
    let interface_source = "\
module std.core.Int.\n\
pub to_string(value: Int): String.\n\
";
    let source = "\
module int_import_consumer.\n\
import std.io.Int.{to_string}.\n\
pub demo(): String ->\n\
    to_string(2).\n\
";
    let diagnostics = check_syntax_output_with_interface(source, interface_source);
    let diagnostic = diagnostics
        .iter()
        .find(|diag| {
            diag.message
                .contains("cannot find module `std.io.Int` for imported function `to_string`")
        })
        .unwrap_or_else(|| panic!("diagnostics: {:?}", diagnostics));
    assert!(
        diagnostic
            .message
            .contains("did you mean `std.core.Int.{to_string}`?"),
        "diagnostics: {:?}",
        diagnostics
    );
    assert_eq!(
        &source[diagnostic.span.start..diagnostic.span.end],
        "to_string",
        "diagnostic should point at selected import item"
    );
}

#[test]
fn syntax_output_imported_list_aliases_do_not_generate_constructor_calls_on_formal_path() {
    let diagnostics = check_syntax_output_with_interface(
        "\
module imported_list_alias_constructor_calls.\n\
import items.{Items}.\n\
pub make(values: List[Int]): Items[Int] ->\n\
    Items(values).\n\
",
        "\
module items.\n\
pub type Items[T] = List[T].\n\
",
    );
    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message == "unknown constructor Items / 1"),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported singleton aliases inhabit transparent unions in calls.
///
/// Inputs:
/// - A provider exposing singleton atom aliases, a scalar union, an opaque
///   nested type, and functions accepting the combined outer union.
/// - A consumer importing the singleton values and selected functions.
///
/// Output:
/// - Test passes when singleton values select scalar overloads and satisfy the
///   combined union without exposing the opaque type representation.
///
/// Transformation:
/// - Exercises interface alias qualification and nested transparent-union
///   expansion at selected imported call boundaries.
#[test]
fn syntax_output_imported_singletons_satisfy_nested_transparent_unions() {
    let diagnostics = check_syntax_output_with_interface(
        "\
module data_type_consumer.\n\
import data_types.{Int64, is_integer, list_type}.\n\
pub scalar(): Bool -> is_integer(Int64).\n\
pub nested(): data_types.Nested -> list_type(Int64).\n\
",
        "\
module data_types.\n\
pub type Int64 = Atom[\"int64\"].\n\
pub type Float64 = Atom[\"float64\"].\n\
pub type Scalar = Int64 | Float64.\n\
pub opaque type Nested = String.\n\
pub type AnyDataType = Scalar | Nested.\n\
pub (_value: AnyDataType) is_integer(): Bool.\n\
pub list_type(_value: Scalar): Nested.\n\
pub list_type(_value: Nested): Nested.\n\
",
    );
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}
