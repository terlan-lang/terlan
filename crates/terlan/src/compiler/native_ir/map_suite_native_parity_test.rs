//! Portable direct-AOT contracts from OTP `map_SUITE` and `map_no_opt_SUITE`.

use std::collections::HashMap;

use super::native_object_test_support::{
    assert_managed_native_object_invocations, NativeObjectInvocation,
};
use super::{emit_native_application_object, status, NativeModule};

fn native_map_module() -> (Vec<NativeModule>, HashMap<String, u64>) {
    lower_source(
        "\
module map_suite_native.\n\
\n\
import std.collections.{List, Map}. import std.collections.Map.{ToMap}.\n\
import std.collections.Iterator.{next}.\n\
import std.core.Option.{None, Some}.\n\
\n\
pub values(): Map[String, Int] ->\n\
    ([{\"first\", 1}, {\"second\", 2}, {\"first\", 3}]).to_map().\n\
pub empty(): Map[String, Int] -> Map[String, Int]().\n\
\n\
pub size_contract(): Bool -> values().size() == 2.\n\
pub empty_contract(): Bool -> empty().is_empty() and empty().size() == 0.\n\
pub duplicate_contract(): Bool ->\n\
    case values().get(\"first\") {\n\
        Some(value) -> value == 3;\n\
        None -> false\n\
    }.\n\
pub missing_contract(): Bool ->\n\
    case values().get(\"missing\") {\n\
        Some(_) -> false;\n\
        None -> true\n\
    }.\n\
pub contains_contract(): Bool ->\n\
    values().contains_key(\"second\") and values().contains_key(\"missing\") == false.\n\
pub pattern_contract(): Bool ->\n\
    case ([{\"first\", 3}]).to_map() {\n\
        {first: found} -> found == 3;\n\
        _ -> false\n\
    }.\n\
pub guarded_pattern_contract(): Bool ->\n\
    case ([{\"first\", 3}]).to_map() {\n\
        {first: found} where found == 3 -> true;\n\
        _ -> false\n\
    }.\n\
pub from_entries_contract(): Bool ->\n\
    ([{\"only\", 9}]).to_map().size() == 1.\n\
pub take_contract(): Bool ->\n\
    case Map.take(values(), \"first\") {\n\
        {Some(value), remaining} ->\n\
            value == 3 and values().contains_key(\"first\") and remaining.contains_key(\"first\") == false and remaining.size() == 1;\n\
        {None, _} -> false\n\
    }.\n\
pub take_missing_contract(): Bool ->\n\
    case Map.take(values(), \"missing\") {\n\
        {None, remaining} -> remaining.size() == 2;\n\
        {Some(_), _} -> false\n\
    }.\n\
pub mutation_contract(): Bool ->\n\
    let users = Map[String, Int]();\n\
    users.put(\"first\", 1);\n\
    users.put(\"second\", 2);\n\
    users.put(\"first\", 3);\n\
    users.remove(\"second\");\n\
    users.size() == 1 and users.contains_key(\"second\") == false.\n\
pub iterator_contract(): Bool ->\n\
    case next(([{1, 10}, {2, 20}]).to_map().iterator()) {\n\
        Some({value: {key, value}, next: _rest}) -> key == 1 and value == 10;\n\
        None -> false\n\
    }.\n\
pub clear_contract(): Bool ->\n\
    let users = values();\n\
    users.clear();\n\
    users.is_empty() and users.size() == 0.\n",
    )
}

fn lower_source(source: &str) -> (Vec<NativeModule>, HashMap<String, u64>) {
    let mut cores = super::source_constructor_test::checked_source_cores(&[
        source,
        include_str!("../../../../../std/collections/Map.terl"),
    ]);
    let retained = cores[0]
        .functions
        .iter()
        .filter(|function| function.public)
        .map(|function| {
            (
                cores[0].module.clone(),
                function.name.clone(),
                function.arity,
            )
        })
        .collect::<Vec<_>>();
    super::prune_application_to_function_roots(&mut cores, &retained)
        .expect("retain collection source providers");
    let modules = NativeModule::lower_application(&cores.iter().collect::<Vec<_>>())
        .expect("lower collection application");
    let exports = modules
        .iter()
        .flat_map(|module| &module.functions)
        .map(|function| (function.name.clone(), function.export_id))
        .collect();
    (modules, exports)
}

#[test]
fn string_map_lookups_use_the_admitted_option_identity() {
    let (modules, exports) = lower_source(
        r#"
module string_map_options.
import std.collections.Map. import std.collections.Map.{ToMap}.
pub type None = std.core.Option.None.
pub type Some[T] = {Atom["some"], value: T}.
pub type Option[T] = None | Some[T].
pub get(): Bool ->
    let values = ([{"status", "ok"}]).to_map();
    values.get("status") == Some("ok")
        and (case values.get("missing") { None -> true; Some(_value) -> false }).
pub take(): Bool ->
    case ([{"status", "ok"}]).to_map().take("status") {
        {Some(value), remaining} -> value == "ok" and remaining.is_empty();
        {None, _remaining} -> false
    }.
"#,
    );
    let object = emit_native_application_object("string-map-options", &modules).unwrap();
    let invocations = ["get", "take"].map(|name| NativeObjectInvocation {
        export_id: exports[name],
        arguments: vec![],
        expected_status: status::OK,
        expected_result: Some(1),
    });
    assert_managed_native_object_invocations("string-map-options", &modules, &object, &invocations);
}

#[test]
fn returned_entry_lists_execute_as_map_inputs() {
    let (modules, exports) = lower_source(
        r#"
module returned_map_entries.
import std.collections.{List, Map}. import std.collections.Map.{ToMap}.
entries(count: Int): List[{String, Int}] ->
    if { count <= 0 -> []; true -> [{"key", count} | entries(count - 1)] }.
from_parameter(values: List[{String, Int}]): Map[String, Int] -> (values).to_map().
pub check(): Bool ->
    (entries(3)).to_map().size() == 1
    and from_parameter([{"other", 7}]).size() == 1.
"#,
    );
    let object = emit_native_application_object("returned-map-entries", &modules).expect("object");
    assert_managed_native_object_invocations(
        "returned-map-entries",
        &modules,
        &object,
        &[NativeObjectInvocation {
            export_id: exports["check"],
            arguments: vec![],
            expected_status: status::OK,
            expected_result: Some(1),
        }],
    );
}

#[test]
fn generic_entry_list_conversion_preserves_key_and_value_arguments() {
    let (modules, exports) = lower_source(
        r#"
module generic_map_entries.
import std.collections.{List, Map}. import std.collections.Map.{ToMap}.
import std.core.Option.{None, Some}.
convert[K, V](values: List[{K, V}]): Map[K, V] -> values.to_map().
pub check(): Bool ->
    case convert([{"key", 7}]).get("key") {
        Some(value) -> value == 7;
        None -> false
    }.
"#,
    );
    let object = emit_native_application_object("generic-map-entries", &modules).expect("object");
    assert_managed_native_object_invocations(
        "generic-map-entries",
        &modules,
        &object,
        &[NativeObjectInvocation {
            export_id: exports["check"],
            arguments: vec![],
            expected_status: status::OK,
            expected_result: Some(1),
        }],
    );
}

#[test]
fn map_portable_contracts_execute_through_linked_native_object() {
    let (modules, exports) = native_map_module();
    let object = emit_native_application_object("map_suite_native", &modules).expect("object");
    let invocations = [
        "size_contract",
        "empty_contract",
        "duplicate_contract",
        "missing_contract",
        "contains_contract",
        "pattern_contract",
        "guarded_pattern_contract",
        "from_entries_contract",
        "take_contract",
        "take_missing_contract",
        "mutation_contract",
        "clear_contract",
        "iterator_contract",
    ]
    .into_iter()
    .map(|function| NativeObjectInvocation {
        export_id: exports[function],
        arguments: Vec::new(),
        expected_status: status::OK,
        expected_result: Some(1),
    })
    .collect::<Vec<_>>();
    assert_managed_native_object_invocations("map-suite-native", &modules, &object, &invocations);
}

#[test]
fn large_map_crosses_the_indexed_threshold_through_linked_native_object() {
    let entries = (0..160)
        .map(|value| format!("{{{value}, {}}}", value * 3))
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!(
        "module map_suite_large_native.\n\n\
         import std.collections.Map. import std.collections.Map.{{ToMap}}.\n\
         import std.core.Option.{{None, Some}}.\n\n\
         pub values(): Map[Int, Int] -> ([{entries}]).to_map().\n\
         pub contract(): Bool ->\n\
             case values().get(159) {{\n\
                 Some(value) -> values().size() == 160 and value == 477;\n\
                 None -> false\n\
             }}.\n"
    );
    let (modules, exports) = lower_source(&source);
    let object =
        emit_native_application_object("map_suite_large_native", &modules).expect("large object");
    assert_managed_native_object_invocations(
        "map-suite-large-native",
        &modules,
        &object,
        &[NativeObjectInvocation {
            export_id: exports["contract"],
            arguments: Vec::new(),
            expected_status: status::OK,
            expected_result: Some(1),
        }],
    );
}

#[test]
fn map_no_opt_variant_has_one_deterministic_direct_aot_image() {
    let (modules, _) = native_map_module();
    let first = emit_native_application_object("map_suite_no_opt", &modules).expect("first object");
    let second =
        emit_native_application_object("map_suite_no_opt", &modules).expect("second object");
    assert_eq!(first, second);
}
