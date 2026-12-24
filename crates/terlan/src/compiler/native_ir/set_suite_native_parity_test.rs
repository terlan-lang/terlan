//! Portable direct-AOT contracts for the complete persistent `Set` surface.

use std::collections::HashMap;

use super::native_object_test_support::{
    assert_managed_native_object_invocations, NativeObjectInvocation,
};
use super::{emit_native_application_object, status, NativeModule};

fn native_set_module() -> (Vec<NativeModule>, HashMap<String, u64>) {
    lower_source(
        "\
module set_suite_native.\n\
\n\
import std.collections.{List, Set}. import std.collections.Set.{ToSet}.\n\
import std.collections.Iterator.{next}.\n\
import std.core.Option.{None, Some}.\n\
\n\
pub values(): Set[Int] -> ([1, 1, 2]).to_set().\n\
pub empty(): Set[Int] -> Set[Int]().\n\
\n\
pub size_contract(): Bool -> values().size() == 2.\n\
pub empty_contract(): Bool -> empty().is_empty() and empty().size() == 0.\n\
pub contains_contract(): Bool ->\n\
    values().contains(2) and values().contains(9) == false.\n\
pub mutation_contract(): Bool ->\n\
    let items = empty();\n\
    items.add(1);\n\
    items.add(2);\n\
    items.add(2);\n\
    items.remove(1);\n\
    items.size() == 1 and items.contains(2) and items.contains(1) == false.\n\
pub clear_contract(): Bool ->\n\
    let items = values();\n\
    items.clear();\n\
    items.is_empty() and items.size() == 0.\n\
pub iterator_contract(): Bool ->\n\
    case next(values().iterator()) {\n\
        Some({value: value, next: _rest}) -> value == 1;\n\
        None -> false\n\
    }.\n\
pub implicit_new_contract(): Bool ->\n\
    let items = Set();\n\
    items.is_empty().\n\
pub positional_constructor_contract(): Bool ->\n\
    let items = Set(1, 1, 2);\n\
    items.size() == 2 and items.contains(2).\n",
    )
}

fn lower_source(source: &str) -> (Vec<NativeModule>, HashMap<String, u64>) {
    let mut cores = super::source_constructor_test::checked_source_cores(&[
        source,
        include_str!("../../../../../std/collections/Set.terl"),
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
fn set_portable_contracts_execute_through_linked_native_object() {
    let (modules, exports) = native_set_module();
    let object = emit_native_application_object("set_suite_native", &modules).expect("object");
    let invocations = [
        "size_contract",
        "empty_contract",
        "contains_contract",
        "mutation_contract",
        "clear_contract",
        "iterator_contract",
        "implicit_new_contract",
        "positional_constructor_contract",
    ]
    .into_iter()
    .map(|function| NativeObjectInvocation {
        export_id: exports[function],
        arguments: Vec::new(),
        expected_status: status::OK,
        expected_result: Some(1),
    })
    .collect::<Vec<_>>();
    assert_managed_native_object_invocations("set-suite-native", &modules, &object, &invocations);
}

#[test]
fn conditional_set_updates_cross_native_joins_without_changing_snapshots() {
    super::source_constructor_test::check_sources(&[
        r#"module conditional_set.
import std.collections.Set.
added(keys: Set[String], enabled: Bool): Bool ->
    let prior = keys;
    let done = if { enabled -> keys.add("a"); _ -> Unit };
    done == Unit and prior.size() == 0
        and keys.size() == (if { enabled -> 1; _ -> 0 }).
pub check(): Bool -> added(Set(), true) and added(Set(), false).
"#,
        include_str!("../../../../../std/collections/Set.terl"),
    ]);
}
