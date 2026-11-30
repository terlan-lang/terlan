//! Host bindings are checked through the real Terlan frontend and JS backend.

use super::*;

#[test]
fn real_array_program_compiles_with_explicit_type_arguments_and_call_scrutinee() {
    let source = r#"module tests.js.ArrayCompilation.
import std.js.Array.
import std.js.Array.{ToArray}.
pub check(): Bool ->
    let values = [10, 20, 30].to_array();
    values.length() == 3 and values.get_at(1) == 20
        and case values.to_list() { [10, 20, 30] -> true; _ -> false }.
"#;
    let javascript = compiled(source);
    execute(
        &javascript,
        "if (check() !== true) throw new Error('array conversion failed');",
    );
}

#[test]
fn case_call_scrutinee_runs_once_with_lexical_state_preserved() {
    let source = r#"module tests.js.CaseCompilation.
pub check(read: (Int) -> Int, expected: Int): Bool ->
    case read(1) { 1 -> expected == 17; _ -> false }.
"#;
    let javascript = compiled(source);
    execute(&javascript, "let reads = 0; if (!check(value => { reads++; return value; }, 17) || reads !== 1) throw new Error('case scrutinee repeated'); if (check(() => 2, 17) !== false) throw new Error('case fallback failed');");
}

#[test]
fn javascript_reserved_parameter_names_preserve_their_values() {
    let source = r#"module tests.js.ReservedBindings.
pub check(default: Int, arguments: Int): Int ->
    let eval = default + arguments;
    case eval { 42 -> eval; _ -> default }.
"#;
    execute(&compiled(source), "if (check(17, 25) !== 42 || check(3, 4) !== 3) throw new Error('reserved binding was lost');");
}

#[test]
fn foreign_operations_reject_unknown_names_and_incorrect_arities() {
    assert!(adapter("std.js.String.to_core", 2)
        .unwrap_err()
        .to_string()
        .contains("expects 1 arguments"));
    assert!(adapter("std.js.Dom.Element.missing", 1)
        .unwrap_err()
        .to_string()
        .contains("unsupported host operation"));
}

#[test]
fn callable_host_values_invoke_the_function_and_preserve_optional_arguments() {
    let call: crate::support::js_binding_registry::Member =
        serde_json::from_value(serde_json::json!({
            "name": "call", "js_name": "", "kind": "call", "arity": 3,
            "return_type": "std.js.String.JsString",
            "parameters": [
                {"optional": false, "type": "std.js.String.JsString"},
                {"optional": true, "type": "std.js.String.JsString"}
            ]
        }))
        .unwrap();
    let expression = member_expression(&call).unwrap();
    execute("", &format!("const a0 = (name, separator = '!') => name + separator; a0.call = () => {{ throw new Error('called a property'); }}; const a1 = 'hello'; const run = (a2) => {expression}; if (run('none') !== 'hello!' || run(['some', '?']) !== 'hello?') throw new Error('lost optional call arguments');"));
}

#[test]
fn constructor_host_values_use_new_and_spread_the_typed_rest_argument() {
    let construct: crate::support::js_binding_registry::Member =
        serde_json::from_value(serde_json::json!({
            "name": "new", "js_name": "", "kind": "construct", "arity": 3,
            "return_type": "fixture.Instance",
            "parameters": [
                {"optional": false, "type": "std.js.String.JsString"},
                {"optional": false, "rest": true, "type": "std.js.Array[Bool]"}
            ]
        }))
        .unwrap();
    let expression = member_expression(&construct).unwrap();
    execute("", &format!("const a0 = class {{ constructor(label, ...flags) {{ this.label = label; this.flags = flags; }} }}; const a1 = 'ready'; const a2 = [true, false]; const value = {expression}; if (!(value instanceof a0) || value.label !== 'ready' || String(value.flags) !== 'true,false') throw new Error('constructor call changed shape');"));
}

#[test]
fn tuple_pack_flattens_one_rest_array_and_preserves_fixed_slot_identity() {
    let pack: crate::support::js_binding_registry::Member =
        serde_json::from_value(serde_json::json!({
            "name": "pack", "js_name": "", "kind": "tuple_pack", "arity": 3,
            "return_type": "fixture.Recipe",
            "parameters": [
                {"optional": false, "type": "std.js.Number.JsNumber"},
                {"optional": false, "rest": true, "type": "std.js.Array[std.js.String.JsString]"},
                {"optional": false, "type": "(std.js.String.JsString) -> Bool"}
            ]
        }))
        .unwrap();
    let expression = member_expression(&pack).unwrap();
    execute("", &format!("const a0 = 7; const a1 = ['left', 'right']; const a2 = value => value === 'ok'; const tuple = {expression}; if (tuple.length !== 4 || tuple[0] !== 7 || tuple[1] !== 'left' || tuple[2] !== 'right' || tuple[3] !== a2) throw new Error('tuple slots drifted');"));
}

#[test]
fn recursive_list_patterns_and_integer_text_execute_in_javascript() {
    let source = r#"module tests.js.ListPatterns.
import std.core.Int.{to_string}.
pub count(values: List[Int]): Int ->
    case values { [] -> 0; [_head | tail] -> 1 + count(tail) }.
pub nested(values: List[Int]): Int ->
    case values { [first | [second | _rest]] -> first + second; _ -> 0 }.
pub text(value: Int): String -> to_string(value) + "px".
"#;
    execute(&compiled(source), "if (count([4, 5, 6]) !== 3 || count([]) !== 0 || nested([7, 8, 9]) !== 15 || nested([7]) !== 0 || text(120) !== '120px') throw new Error('Terlan list or integer semantics changed'); let rejected = false; try { count(null); } catch { rejected = true; } if (!rejected) throw new Error('unmatched case was accepted');");
}

#[test]
fn float_rounding_preserves_pointer_offsets_in_javascript() {
    let source = r#"module tests.js.FloatRounding.
import std.core.Float.{floor, ceil}.
pub down(value: Float): Float -> floor(value).
pub up(value: Float): Float -> ceil(value).
pub shifted(pointer: Float, grab_offset: Float): Float -> floor(pointer - grab_offset).
"#;
    execute(&compiled(source), "if (down(15.8) !== 15 || down(-0.2) !== -1 || up(15.2) !== 16 || up(-1.8) !== -1 || shifted(29.8, 30) !== -1) throw new Error('float rounding changed');");
}

#[test]
fn scientific_float_intrinsics_execute_in_javascript() {
    let source = r#"module tests.js.FloatScientific.
import std.core.Float.{acos, acosh, asin, asinh, atan, atan2, atanh, cbrt, cos, cosh, exp, exp2, expm1, hypot, log, log10, log1p, log2, pow, round, sin, sinh, sqrt, tan, tanh, trunc}.
pub check(): Bool ->
    log(1.0) == 0.0
        and atan(0.0) == 0.0
        and sqrt(9.0) == 3.0
        and round(-2.5) == -3.0
        and trunc(-2.9) == -2.0
        and exp(0.0) == 1.0
        and log2(8.0) == 3.0
        and log10(100.0) == 2.0
        and cbrt(27.0) == 3.0
        and sin(0.0) == 0.0
        and cos(0.0) == 1.0
        and tan(0.0) == 0.0
        and asin(0.0) == 0.0
        and acos(1.0) == 0.0
        and sinh(0.0) == 0.0
        and cosh(0.0) == 1.0
        and tanh(0.0) == 0.0
        and asinh(0.0) == 0.0
        and acosh(1.0) == 0.0
        and atanh(0.0) == 0.0
        and exp2(3.0) == 8.0
        and expm1(0.0000000000000001) == 0.0000000000000001
        and log1p(0.0000000000000001) == 0.0000000000000001
        and pow(2.0, 10.0) == 1024.0
        and atan2(0.0, 1.0) == 0.0
        and hypot(3.0, 4.0) == 5.0.
"#;
    execute(
        &compiled(source),
        "if (!check()) throw new Error('scientific Float intrinsic changed');",
    );
}

#[test]
fn exact_float_to_int_conversion_executes_in_javascript() {
    let source = r#"module tests.js.FloatToIntExact.
import type std.core.Option.
pub exact(value: Float): Option[Int] -> value.to_int_exact().
"#;
    execute(
        &compiled(source),
        "const accepted = exact(42); if (!Array.isArray(accepted) || accepted[0] !== 'some' || accepted[1] !== 42) throw new Error('integral Float conversion failed'); for (const value of [42.5, 9223372036854775808, Infinity, NaN]) if (exact(value) !== 'none') throw new Error('invalid Float conversion was accepted');",
    );
}

#[test]
fn checked_integer_mul_div_executes_in_javascript() {
    let source = r#"module tests.js.IntCheckedMulDiv.
import std.core.Int.{checked_mul_div}.
import type std.core.Option.
pub calculate(left: Int, multiplier: Int, divisor: Int): Option[Int] ->
    checked_mul_div(left, multiplier, divisor).
"#;
    execute(
        &compiled(source),
        "const accepted = calculate(6, 7, 2); if (!Array.isArray(accepted) || accepted[0] !== 'some' || accepted[1] !== 21) throw new Error('checked multiply-divide failed'); const widened = calculate(Number.MAX_SAFE_INTEGER, 2, 2); if (!Array.isArray(widened) || widened[1] !== Number.MAX_SAFE_INTEGER) throw new Error('widened intermediate failed'); for (const args of [[1, 1, 0], [Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER, 1]]) if (calculate(...args) !== 'none') throw new Error('invalid multiply-divide was accepted');",
    );
}

#[test]
fn optional_generic_host_values_distinguish_null_from_missing() {
    for kind in ["property", "method"] {
        let member = serde_json::from_value(serde_json::json!({
            "name": "view", "js_name": "view", "kind": kind, "arity": 1,
            "return_type": "Option[Value]", "undefined_only": true,
        }))
        .unwrap();
        let expression = member_expression(&member).unwrap();
        let value = if kind == "method" {
            "() => value"
        } else {
            "value"
        };
        execute("", &format!("for (const value of [null, undefined, {{id: 7}}]) {{ const a0 = {{view: {value}}}; const result = {expression}; if (value === undefined ? result !== 'none' : !Array.isArray(result) || result[0] !== 'some' || result[1] !== value) throw new Error('optional generic value changed'); }}"));
    }
}

#[test]
fn declaration_callback_adapters_preserve_object_identity_and_javascript_names() {
    let member = serde_json::from_value(serde_json::json!({
        "name": "with_members", "js_name": "", "kind": "mixin", "arity": 3,
        "return_type": "BindingTarget", "js_names": ["$onInit", "$onDestroy"],
        "parameters": [{"optional": false, "type": "() -> Unit"}, {"optional": false, "type": "() -> Unit"}],
    })).unwrap();
    let expression = member_expression(&member).unwrap();
    execute("", &format!("const calls = []; const a0 = {{state: 42}}; const a1 = function() {{ if (this !== a0) throw new Error('callback receiver changed'); calls.push('init'); }}; const a2 = () => calls.push('destroy'); const result = {expression}; result.$onInit(); result.$onDestroy(); if (result !== a0 || result.state !== 42 || calls.join(',') !== 'init,destroy') throw new Error('lifecycle adapter lost state or callbacks');"));
}

#[test]
fn primitive_unit_values_cross_callbacks_in_javascript() {
    let source = r#"module tests.js.UnitValues.
pub completed(): Unit -> Unit.
pub check(effect: () -> Unit): Bool ->
    let value = effect();
    value == Unit.
"#;
    execute(&compiled(source), "let calls = 0; if (completed() !== 'unit' || !check(() => { calls++; return completed(); }) || calls !== 1) throw new Error('Unit did not retain its singleton value');");
}

#[test]
fn optional_values_construct_through_the_checked_frontend() {
    let source = r#"module tests.js.OptionalConstruction.
import std.core.Option.{Option, Some}.
pub boxed(value: Bool): Option[Bool] -> Some(value).
"#;
    execute(&compiled(source), "const result = boxed(true); if (!Array.isArray(result) || result[0] !== 'some' || result[1] !== true) throw new Error('present optional value changed');");
}

fn compiled(source: &str) -> String {
    let artifacts = crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
        "tests/js/Compilation.terl",
        source,
        crate::DiagnosticFormat::default(),
        None,
        crate::validation::native_policy::NativePolicy::default(),
        crate::validation::target_profile::TargetProfile::JsBrowser,
    )
    .expect("compile the Terlan application");
    crate::commands::emit_js::emit_core_module_with_template_runtime(
        &artifacts.core,
        &artifacts.syntax_output,
        std::path::Path::new("tests/js/Compilation.terl"),
        crate::validation::target_profile::TargetProfile::JsBrowser,
        None,
    )
    .expect("emit checked JavaScript")
    .unwrap_or_else(|| panic!("unsupported application CoreIR: {:#?}", artifacts.core))
}

fn execute(javascript: &str, assertion: &str) {
    let result = std::process::Command::new("node")
        .args([
            "--input-type=module",
            "--eval",
            &format!("{javascript}\n{assertion}"),
        ])
        .output()
        .expect("execute emitted JavaScript");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn record_construction_preserves_host_keys_and_nullable_payload_identity() {
    let member = serde_json::from_value(serde_json::json!({
        "name": "construct", "js_name": "type", "kind": "record", "arity": 4,
        "return_type": "Host[Value]", "js_names": ["type", "WAITING", "view", "__proto__"],
        "parameters": [
            {"optional": false, "type": "String"},
            {"optional": false, "type": "Bool"},
            {"optional": false, "type": "Option[Value]", "undefined_only": true},
            {"optional": false, "type": "Value"},
        ],
    }))
    .unwrap();
    let expression = member_expression(&member).unwrap();
    execute("", &format!("const a0 = 'move'; const a1 = true; const a3 = {{marker: 42}}; for (const payload of [null, undefined, {{id: 7}}]) {{ const a2 = payload === undefined ? 'none' : ['some', payload]; const result = {expression}; if (result.type !== 'move' || result.WAITING !== true || result.view !== payload || result.__proto__ !== a3 || Object.getPrototypeOf(result) !== Object.prototype || !Object.hasOwn(result, '__proto__')) throw new Error('record construction changed host data'); }}"));
}

#[test]
fn property_setters_preserve_proxy_receivers_and_optional_null_semantics() {
    for (undefined_only, missing) in [(true, "undefined"), (false, "null")] {
        let member = serde_json::from_value(serde_json::json!({
            "name": "set_view", "js_name": "view", "kind": "setter", "arity": 2,
            "return_type": "Unit", "js_names": ["view"],
            "parameters": [{"optional": false, "type": "Option[Value]", "undefined_only": undefined_only}],
        })).unwrap();
        let expression = member_expression(&member).unwrap();
        execute("", &format!("for (const value of [null, {{id: 7}}]) {{ let writes = 0; let received; let receiver; const a0 = new Proxy({{view: 'previous'}}, {{set(target, key, value, proxy) {{writes++; received = value; receiver = proxy; return Reflect.set(target, key, value, proxy);}}}}); let a1 = ['some', value]; if ({expression} !== 'unit' || writes !== 1 || receiver !== a0 || received !== value || a0.view !== value) throw new Error('setter lost identity or repeated a write'); a1 = 'none'; if ({expression} !== 'unit' || writes !== 2 || a0.view !== {missing}) throw new Error('missing field changed semantics'); }}"));
    }
}

#[test]
fn qualified_host_types_preserve_unit_and_option_values() {
    for return_type in ["Unit", "std.core.Unit", "std.core.Unit.Unit"] {
        let member = serde_json::from_value(serde_json::json!({
            "name": "complete", "js_name": "complete", "kind": "method", "arity": 1,
            "return_type": return_type,
        }))
        .unwrap();
        let expression = member_expression(&member).unwrap();
        execute("", &format!("let calls = 0; const a0 = {{complete() {{ calls++; return undefined; }}}}; if ({expression} !== 'unit' || calls !== 1) throw new Error('qualified Unit was lost');"));
    }
    for return_type in [
        "Option[Value]",
        "std.core.Option[Value]",
        "std.core.Option.Option[Value]",
    ] {
        let member = serde_json::from_value(serde_json::json!({
            "name": "view", "js_name": "view", "kind": "property", "arity": 1,
            "return_type": return_type,
        }))
        .unwrap();
        let expression = member_expression(&member).unwrap();
        execute("", &format!("let reads = 0; let value = {{id: 7}}; const a0 = {{get view() {{ reads++; return value; }}}}; let result = {expression}; if (result[0] !== 'some' || result[1] !== value || reads !== 1) throw new Error('qualified Option was lost'); value = null; result = {expression}; if (result !== 'none' || reads !== 2) throw new Error('qualified None was lost');"));
        let parameter =
            serde_json::from_value(serde_json::json!({"optional": false, "type": return_type}))
                .unwrap();
        let argument = parameter_argument(&parameter, "a1");
        execute("", &format!("let a1 = 'none'; if ({argument} !== null) throw new Error('qualified absent argument was lost'); const value = {{id: 9}}; a1 = ['some', value]; if ({argument} !== value) throw new Error('qualified argument identity was lost');"));
    }
}

#[test]
fn browser_dom_fixture_compiles_and_preserves_nullable_host_values() {
    let javascript = compiled(include_str!(
        "../../../../../tests/js/fixtures/Interop.terl"
    ));
    execute(&javascript, "let reads = 0; let target = null; const event = {get target() {reads++; return target;}}; if (event_target(event) !== 'none' || event_has_target(event) !== false || reads !== 2) throw new Error('absent target changed'); target = {id: 7}; const result = event_target(event); if (result[0] !== 'some' || result[1] !== target || event_has_target(event) !== true || reads !== 4) throw new Error('present target changed');");
}

#[test]
fn interpolation_preserves_generic_exports_and_expression_order() {
    let source = r#"module tests.js.InterpolationOrder.
pub identity[T](value: T): T -> value.
pub render(next: () -> Int): String -> "${next()}|${next()}".
"#;
    execute(&compiled(source), "let calls = 0; if (render(() => ++calls) !== '1|2' || calls !== 2 || identity(42) !== 42 || identity('text') !== 'text') throw Error('interpolation or generic export changed');");
}

/// The browser consumer must compile every shipped Array test body.
#[test]
fn shipped_array_consumer_executes_empty_and_nonempty_conversions() {
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../std/js/ArrayTest.terl"
    ));
    execute(
        &compiled(source),
        "if (!array_conversion_preserves_length_order_and_indexing() || !empty_array_conversion_preserves_zero_length()) throw new Error('shipped Array conversion contract failed');",
    );
}
