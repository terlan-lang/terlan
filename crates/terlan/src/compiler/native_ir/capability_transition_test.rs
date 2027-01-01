//! Compiler-to-shard transition checks for declared asynchronous capabilities.

use crate::terlan_hir::resolve_syntax_module_output;
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::lower_syntax_module_output_to_core;

use super::{emit_native_application_object, NativeExpr, NativeModule, NativeTransitionOperation};

fn lower_application(source: &str) -> Vec<NativeModule> {
    let syntax = parse_module_as_syntax_output(source).expect("parse capability source");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    NativeModule::lower_application(&[&core]).expect("lower capability application")
}

/// Verifies compiler-known SQL crosses the same asynchronous VM suspension
/// boundary as every other external capability, including exact parameter
/// type metadata recovered from the function's lexical scope.
#[test]
fn sql_query_suspends_with_typed_parameters_and_emits_native_object() {
    let mut cores = super::source_constructor_test::checked_source_cores(&[
        r#"
module native_sql_capability.
import std.core.Error.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.

pub struct UserRow {
    id: String
}.

pub find(id: String): Result[Option[UserRow], Error] ->
    sql[UserRow] {SELECT id FROM users WHERE id = ${id} LIMIT 1}.
"#,
        include_str!("../../../../../std/core/Error.terl"),
        include_str!("../../../../../std/core/Option.terl"),
        include_str!("../../../../../std/core/Result.terl"),
    ]);
    super::prune_application_to_function_roots(
        &mut cores,
        &[("native_sql_capability".into(), "find".into(), 1)],
    )
    .expect("retain SQL query and its standard providers");
    let modules = NativeModule::lower_application(&cores.iter().collect::<Vec<_>>())
        .expect("lower typed SQL capability");
    let function = modules[0]
        .functions
        .iter()
        .find(|function| function.name == "find")
        .expect("missing SQL function");
    assert!(matches!(
        function.body,
        NativeExpr::Suspend {
            operation: NativeTransitionOperation::Capability,
            ref arguments,
            ..
        } if matches!(arguments.first(), Some(NativeExpr::Int(42)))
            && arguments.len() == 15
    ));

    emit_native_application_object("native_sql_capability", &modules)
        .expect("emit typed SQL capability object");
}

/// Verifies a source-recursive helper that becomes a synchronous native tail
/// loop can still complete through a caller-owned `CallThen` continuation.
#[test]
fn synchronous_native_tail_helper_completes_call_then() {
    let modules = lower_application(
        "module native_synchronous_tail_helper.\n\n\
         pub gather(remaining: Int, text: String): String ->\n\
             if {\n\
                 remaining == 0 -> text;\n\
                 true -> gather(remaining - 1, text + \"x\")\n\
             }.\n\n\
         pub matches(): Bool -> gather(2, \"\") == \"xx\".\n",
    );

    emit_native_application_object("native_synchronous_tail_helper", &modules)
        .expect("emit synchronous tail helper caller");
}
