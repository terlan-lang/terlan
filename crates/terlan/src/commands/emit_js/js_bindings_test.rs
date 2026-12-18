//! Host bindings are checked through the real Terlan frontend and JS backend.

use super::*;

#[test]
fn heterogeneous_array_conversion_keeps_host_values() {
    let javascript = compiled(
        r#"module tests.js.HeterogeneousArray.
import std.js.Array.{ToArray}.
import std.js.{Null, Undefined}.
import std.js.Object.{Object as JsObject}.
import std.js.Null.{Null}.
import std.js.Undefined.{Undefined}.
import std.js.ReadonlyArray.{ReadonlyArray}.
pub mixed(value: JsObject): ReadonlyArray[String | JsObject | Null | Undefined] ->
    ["ready", value, Null.value(), Undefined.value()].to_array().as_readonly().
pub reordered(value: JsObject): ReadonlyArray[JsObject | Undefined | String | Null] ->
    [value, Undefined.value(), "ready", Null.value()].to_array().as_readonly().
"#,
    );
    execute(
        &javascript,
        "const value = {}; const result = mixed(value); if (!Array.isArray(result) || result.length !== 4 || result[0] !== 'ready' || result[1] !== value || result[2] !== null || result[3] !== undefined) throw new Error('heterogeneous array changed');
         const other = reordered(value); if (!Array.isArray(other) || other.length !== 4 || other[0] !== value || other[1] !== undefined || other[2] !== 'ready' || other[3] !== null) throw new Error('reordered values changed');",
    );
}

#[test]
fn real_array_program_compiles_with_explicit_type_arguments_and_call_scrutinee() {
    let source = r#"module tests.js.ArrayCompilation.
import std.js.Array. import std.js.Array.{ToArray}.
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
fn unknown_boolean_conversion_preserves_the_javascript_value() {
    let javascript = compiled(
        r#"module tests.js.UnknownBool.
import std.js.Record.
import std.js.Record.{as_object}.
import std.js.Unknown.
import std.js.Unknown.{as_bool, as_string}.
import std.js.Unknown.{Unknown}.
pub read(value: Unknown): std.core.Option[Bool] -> value.as_bool().
pub read_text(value: Unknown): std.core.Option[std.js.String.JsString] -> value.as_string().
pub box(value: Bool): Unknown -> Unknown.from_bool(value).
pub object(): Unknown ->
    let record = Record.from_entries[Bool]([{"ready", true}]);
    Unknown.from_object(record.as_object()).
"#,
    );
    execute(&javascript, "if (box(false) !== false || read(false)[1] !== false || read('false') !== 'none' || read_text('ready')[1] !== 'ready' || read_text(false) !== 'none' || object().ready !== true) throw new Error('unknown or record conversion changed');");
}

#[test]
fn typed_callbacks_can_return_raw_javascript_nullish_values() {
    let javascript = compiled(
        r#"module tests.js.UndefinedCallback.
import std.js.{Null, Undefined}.
import std.js.Null.{Null}.
import std.js.Callable.{AnyArguments, UndefinedOr, VariadicFunction}.
pub choose(found: Bool): UndefinedOr[Int] ->
    if { found -> 7; true -> Undefined.value() }.
pub callback(): VariadicFunction[AnyArguments, UndefinedOr[Int]] -> choose.
pub null_value(): Null -> Null.value().
"#,
    );
    execute(
        &javascript,
        "if (callback() !== choose || choose(true) !== 7 || choose(false) !== undefined || null_value() !== null) throw new Error('callback result or identity changed');",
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
    assert!(
        adapter("std.js.Array.as_readonly", 2, false, &mut BTreeMap::new())
            .unwrap_err()
            .to_string()
            .contains("expects 1 arguments")
    );
    assert!(
        adapter("std.js.Dom.Element.missing", 1, false, &mut BTreeMap::new())
            .unwrap_err()
            .to_string()
            .contains("unsupported host operation")
    );
}

#[test]
fn javascript_string_signatures_use_core_strings_without_conversion() {
    let javascript = compiled(include_str!("../../../../../std/js/StringTest.terl"));
    execute(
        &javascript,
        "if (!strings_share_values_without_conversion()) throw new Error('string values changed at the host boundary');",
    );
}

#[test]
fn fixed_method_keys_are_passed_as_string_values() {
    let member = serde_json::from_value(serde_json::json!({
        "name": "get_quoted",
        "js_name": "get",
        "kind": "method",
        "arity": 1,
        "return_type": "std.js.String.JsString",
        "fixed_key": "a\"b",
    }))
    .unwrap();
    let expression = member_expression(&member, None).unwrap();
    execute(
        &format!("function read(a0) {{ return {expression}; }}"),
        r#"if (read({get(key) { return key; }}) !== 'a"b') throw new Error('key changed');"#,
    );
}

#[test]
fn host_predicates_call_the_method_once_and_return_the_original_argument() {
    let member = serde_json::from_value(serde_json::json!({
        "name": "check", "js_name": "check", "kind": "method", "arity": 3,
        "return_type": "std.core.Option[std.js.Object]",
        "parameters": [
            {"optional": false, "type": "std.js.String.JsString"},
            {"optional": false, "type": "std.js.Unknown"},
        ],
        "predicate_subject": 1,
    }))
    .unwrap();
    let expression = member_expression(&member, None).unwrap();
    execute(
        &format!("function narrow(a0, a1, a2) {{ return {expression}; }}"),
        r#"
        let checks = 0;
        const value = {};
        const receiver = {
          check(label, input) {
            if (this !== receiver || (input !== value && input !== undefined)) {
              throw new Error('guard arguments changed');
            }
            checks++;
            return label === 'keep';
          },
        };
        const kept = narrow(receiver, 'keep', value);
        const acceptedUndefined = narrow(receiver, 'keep', undefined);
        const discarded = narrow(receiver, 'discard', value);
        if (kept[0] !== 'some' || kept[1] !== value ||
            acceptedUndefined[0] !== 'some' || acceptedUndefined[1] !== undefined ||
            discarded !== 'none' || checks !== 3) {
          throw new Error('predicate result or identity changed');
        }
        "#,
    );
}

#[test]
fn index_host_operations_preserve_property_keys_and_proxy_access() {
    let operation = |kind, arity, return_type| {
        let params = (0..arity - 1)
            .map(|_| serde_json::json!({"optional": false, "type": "std.js.Unknown"}))
            .collect::<Vec<_>>();
        let member = serde_json::from_value(serde_json::json!({
            "name": "index", "js_name": "[symbol]", "kind": kind, "arity": arity,
            "return_type": return_type, "parameters": params,
        }))
        .unwrap();
        member_expression(&member, None).unwrap()
    };
    let read = operation("index", 2, "std.js.Unknown");
    let write = operation("index_set", 3, "std.core.Unit");
    execute(
        &format!("const read = (a0, a1) => {read}; const write = (a0, a1, a2) => {write};"),
        r#"
        const first = Symbol('index'), second = Symbol('index');
        const events = [];
        const obj = new Proxy({}, {
            get(target, key) { return Reflect.get(target, key); },
            set(target, key, value) { events.push(key); return Reflect.set(target, key, value); }
        });
        if (write(obj, first, null) !== 'unit' || read(obj, first) !== null ||
            read(obj, second) !== undefined || write(obj, 2, 'two') !== 'unit' ||
            read(obj, '2') !== 'two' || events.length !== 2 ||
            events[0] !== first || events[1] !== '2') throw new Error('index access changed');
        "#,
    );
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
    let expression = member_expression(&call, None).unwrap();
    execute("", &format!("const a0 = (name, separator = '!') => name + separator; a0.call = () => {{ throw new Error('called a property'); }}; const a1 = 'hello'; const run = (a2) => {expression}; if (run('none') !== 'hello!' || run(['some', '?']) !== 'hello?') throw new Error('lost optional call arguments');"));
}

#[test]
fn mixed_invocation_guards_leave_ambiguous_values_untouched() {
    let operation = |kind| {
        let member = serde_json::from_value(serde_json::json!({
            "name": "invoke", "js_name": "", "kind": kind, "arity": 2,
            "return_type": "std.core.Option[std.js.Unknown]",
            "parameters": [{"optional": false, "rest": true, "type": "std.js.Array[std.js.Unknown]"}],
        }))
        .unwrap();
        member_expression(&member, None).unwrap()
    };
    let call = operation("nonconstructible_call");
    let construct = operation("class_construct");
    execute(
        &format!("const call = (a0, a1) => {call}; const construct = (a0, a1) => {construct};"),
        r#"
        let actions = 0;
        function ambiguous() { actions++; }
        const proxy = new Proxy(ambiguous, {
            get() { throw new Error('probe read an application property'); },
            construct() { throw new Error('probe entered the application constructor'); }
        });
        class /* comment */ Factory {
            constructor(label) { actions++; this.label = label; }
        }
        const method = {class /* comment */ (value) { return value; }}.class;
        if (call(proxy, []) !== 'none' || construct(proxy, []) !== 'none' ||
            call(Factory, []) !== 'none' || construct(method, []) !== 'none' ||
            construct(Factory.bind(null), []) !== 'none' || actions !== 0) {
            throw new Error('ambiguous receiver was invoked');
        }
        const empty = call(() => undefined, []);
        const built = construct(Factory, ['instance']);
        if (empty[0] !== 'some' || empty[1] !== undefined ||
            call(method, ['method'])[1] !== 'method' ||
            built[0] !== 'some' || !(built[1] instanceof Factory) ||
            built[1].label !== 'instance' || actions !== 1) {
            throw new Error('guard changed the checked invocation');
        }
        "#,
    );
}

#[test]
fn module_functions_keep_free_call_semantics_and_argument_types() {
    let member = serde_json::from_value(serde_json::json!({
        "name": "interpret", "js_name": "interpret", "kind": "module_function",
        "js_module": "fixture-package/runtime", "arity": 2,
        "return_type": "std.js.String.JsString",
        "parameters": [
            {"optional": true, "type": "std.js.String.JsString"},
            {"optional": false, "rest": true, "type": "std.js.Array[Bool]"}
        ]
    }))
    .unwrap();
    let expression = member_expression(&member, Some("runtime")).unwrap();
    execute(
        &format!("function run(a0, a1) {{ return {expression}; }}"),
        r#"
const runtime = {
    interpret(label = "default", ...flags) {
        if (this !== undefined) throw new Error("module export acquired a receiver");
        return label + ":" + flags.join(",");
    },
};
if (run("none", [true, false]) !== "default:true,false" ||
    run(["some", "given"], []) !== "given:") {
    throw new Error("module export arguments changed");
}
"#,
    );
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
    let expression = member_expression(&construct, None).unwrap();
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
    let expression = member_expression(&pack, None).unwrap();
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
import std.core.Option.
pub exact(value: Float): Option[Int] -> value.to_int_exact().
"#;
    execute(
        &compiled(source),
        "const accepted = exact(42); if (!Array.isArray(accepted) || accepted[0] !== 'some' || accepted[1] !== 42) throw new Error('integral Float conversion failed'); for (const value of [42.5, 9223372036854775808, Infinity, NaN]) if (exact(value) !== 'none') throw new Error('invalid Float conversion was accepted');",
    );
}

#[test]
fn checked_rounded_multiply_divide_executes_in_javascript() {
    let source = r#"module tests.js.CheckedMulDivRound.
import std.core.Option.
pub scaled(left: Int, multiplier: Int, divisor: Int): Option[Int] ->
    left.checked_mul_div_round(multiplier, divisor).
"#;
    execute(
        &compiled(source),
        "const rows = [[7,1,2,4],[-7,1,2,-4],[7,1,-2,-4],[-7,1,-2,4],[-1000000,1000000,101000000,-9901]]; for (const [left,multiplier,divisor,expected] of rows) { const result = scaled(left,multiplier,divisor); if (!Array.isArray(result) || result[0] !== 'some' || result[1] !== expected) throw new Error('rounded multiply-divide changed'); } if (scaled(1,1,0) !== 'none') throw new Error('zero divisor accepted');",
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
        let expression = member_expression(&member, None).unwrap();
        let value = if kind == "method" {
            "() => value"
        } else {
            "value"
        };
        execute("", &format!("for (const value of [null, undefined, {{id: 7}}]) {{ const a0 = {{view: {value}}}; const result = {expression}; if (value === undefined ? result !== 'none' : !Array.isArray(result) || result[0] !== 'some' || result[1] !== value) throw new Error('optional generic value changed'); }}"));
    }
}

#[test]
fn optional_method_with_nullable_result_preserves_receiver_and_promise() {
    let member = serde_json::from_value(serde_json::json!({
        "name": "restore", "js_name": "restore", "kind": "method", "arity": 1,
        "return_type": "std.core.Option[Value | std.js.Promise[Value | std.js.Null]]",
        "optional_method": true,
    }))
    .unwrap();
    let expression = member_expression(&member, None).unwrap();
    execute(
        "",
        &format!(
            r#"
        let a0 = {{}};
        if ({expression} !== 'none') throw new Error('missing method did not return None');
        const pending = Promise.resolve(null);
        a0 = {{ pending, restore() {{ return this.pending; }} }};
        const result = {expression};
        if (result[0] !== 'some' || result[1] !== pending) throw new Error('method lost its receiver or promise identity');
    "#
        ),
    );
}

#[test]
fn optional_host_cleanup_returns_a_terlan_unit_function() {
    let member = serde_json::from_value(serde_json::json!({
        "name": "dispose", "js_name": "dispose", "kind": "method", "arity": 1,
        "return_type": "std.core.Option[() -> std.core.Unit]", "undefined_only": true,
    }))
    .unwrap();
    let expression = member_expression(&member, None).unwrap();
    execute(
        "",
        &format!(
            r#"
        let calls = 0;
        let cleanup;
        const a0 = {{dispose() {{ return cleanup; }}}};
        if ({expression} !== 'none') throw new Error('absent cleanup was wrapped');
        cleanup = () => {{ calls++; return 42; }};
        const result = {expression};
        if (result[0] !== 'some' || result[1]() !== 'unit' || calls !== 1) throw new Error('cleanup effect or Unit changed');
    "#
        ),
    );
}

#[test]
fn declaration_callback_adapters_preserve_object_identity_and_javascript_names() {
    let member = serde_json::from_value(serde_json::json!({
        "name": "with_members", "js_name": "", "kind": "mixin", "arity": 3,
        "return_type": "BindingTarget", "js_names": ["$onInit", "$onDestroy"],
        "parameters": [{"optional": false, "type": "() -> Unit"}, {"optional": false, "type": "() -> Unit"}],
    })).unwrap();
    let expression = member_expression(&member, None).unwrap();
    execute("", &format!("const calls = []; const a0 = {{state: 42}}; const a1 = function() {{ if (this !== a0) throw new Error('callback receiver changed'); calls.push('init'); }}; const a2 = () => calls.push('destroy'); const result = {expression}; result.$onInit(); result.$onDestroy(); if (result !== a0 || result.state !== 42 || calls.join(',') !== 'init,destroy') throw new Error('lifecycle adapter lost state or callbacks');"));
}

#[test]
fn primitive_unit_values_cross_callbacks_in_javascript() {
    let source = r#"module tests.js.UnitValues.
import std.core.Option.{None, Option, Some}.
pub completed(): Unit -> Unit.
pub check(effect: () -> Unit): Bool ->
    let value = effect();
    value == Unit.
pub select(first: () -> Unit, second: () -> Unit, use_first: Bool): Bool ->
    let effect = if { use_first -> first; _ -> second };
    effect() == Unit.
pub via_option(value: Option[() -> Unit]): Bool ->
    case value {
        Some(effect) -> effect() == Unit;
        None -> false
    }.
pub raw_missing(read: () -> std.js.Undefined): std.js.Undefined -> read().
"#;
    execute(
        &compiled(source),
        r#"
      let calls = 0;
      const voidCallback = () => { calls++; };
      const ignoredResult = () => { calls++; return 42; };
      if (completed() !== 'unit' || !check(voidCallback) || !check(completed)
          || !select(voidCallback, ignoredResult, true)
          || !select(voidCallback, ignoredResult, false)
          || !via_option(['some', voidCallback]) || via_option('none') || calls !== 4
          || raw_missing(() => undefined) !== undefined) {
        throw new Error('callback results or evaluation counts changed');
      }
    "#,
    );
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
    let expression = member_expression(&member, None).unwrap();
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
        let expression = member_expression(&member, None).unwrap();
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
        let expression = member_expression(&member, None).unwrap();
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
        let expression = member_expression(&member, None).unwrap();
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
        "if (!array_conversion_preserves_length_order_and_indexing() || !empty_array_conversion_preserves_zero_length() || !empty_array_constructor_has_zero_length() || !list_conversion_chains_into_array_operations()) throw new Error('shipped Array conversion contract failed');",
    );
}

#[test]
fn standard_value_constructors_execute_their_source_bodies_in_javascript() {
    let source = r#"module tests.js.ValueConstructors.
import std.core.Error.
pub check(): Bool ->
    let value = Error(Atom["invalid"], "bad input");
    value.message == "bad input".
"#;
    execute(
        &compiled(source),
        "if (!check()) throw Error('source constructor failed');",
    );
}
