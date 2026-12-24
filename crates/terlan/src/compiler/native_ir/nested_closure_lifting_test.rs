use super::*;
use crate::terlan_typeck::{CoreCaseClause, CoreTupleTypeElem};

fn branch(pattern: CorePattern, body: CoreExpr) -> CoreCaseClause {
    CoreCaseClause {
        binding_success: false,
        pattern,
        guard: None,
        body,
    }
}

#[test]
fn case_result_types_use_branch_local_pattern_bindings() {
    let variables = HashMap::from([
        (
            "pair".into(),
            CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::String),
                CoreTupleTypeElem::Type(CoreType::Int),
            ]),
        ),
        ("value".into(), CoreType::Int),
    ]);
    let expression = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Var("pair".into())),
        clauses: vec![
            branch(
                CorePattern::Tuple(vec![
                    CorePattern::Var("value".into()),
                    CorePattern::Wildcard,
                ]),
                CoreExpr::Var("value".into()),
            ),
            branch(CorePattern::Wildcard, CoreExpr::Binary("fallback".into())),
        ],
    };
    assert_eq!(
        infer(
            &expression,
            &variables,
            &HashMap::new(),
            &HashMap::new(),
            "test"
        ),
        Some(CoreType::String)
    );
    assert_eq!(variables.get("value"), Some(&CoreType::Int));
}

#[test]
fn unknown_pattern_types_do_not_inherit_shadowed_outer_types() {
    let expression = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Var("unknown".into())),
        clauses: vec![branch(
            CorePattern::Var("value".into()),
            CoreExpr::Var("value".into()),
        )],
    };
    let variables = HashMap::from([("value".into(), CoreType::String)]);
    assert_eq!(
        infer(
            &expression,
            &variables,
            &HashMap::new(),
            &HashMap::new(),
            "test"
        ),
        None
    );
}

#[test]
fn different_branch_results_do_not_guess_a_capture_type() {
    let expression = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Int(1)),
        clauses: vec![
            branch(CorePattern::Int(1), CoreExpr::Binary("one".into())),
            branch(CorePattern::Wildcard, CoreExpr::Int(0)),
        ],
    };
    assert_eq!(
        infer(
            &expression,
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            "test"
        ),
        None
    );
}

#[test]
fn nested_handler_keeps_callback_projected_from_an_inlined_factory() {
    super::super::source_constructor_test::check_sources(&[r#"
module sample.ProjectedCallback.
struct Endpoint { handle: () -> String }.
struct Route { run: (Int) -> String }.
provider(): String -> "first".
endpoint(access: () -> String): Endpoint -> Endpoint {handle: (() -> access())}.
registered(run: (Int) -> String): Route -> Route(run = run).
route(access: () -> String): Route ->
    let built = endpoint(access);
    let handle = built.handle;
    registered((request: Int) -> handle()).
pub check(): Bool ->
    let first = route(provider);
    let second = route(() -> "second");
    (first.run)(1) == "first" and (second.run)(2) == "second" and (first.run)(3) == "first".
"#]);
}

#[test]
fn named_and_captured_callbacks_survive_nested_constructor_fields() {
    super::super::source_constructor_test::check_sources(&[r#"
module sample.ConstructorCallbacks.
type Measurement = {name: String, count: Int,}.
struct Sink { callback: (Measurement) -> Int }.
struct Box { value: Sink }.
read(item: Measurement): Int -> item.count.
from_box(item: Measurement): Int ->
    let package = Box(value = Sink(callback = read));
    let callback = package.value.callback;
    callback(item).
from_local(item: Measurement, extra: Int): Int ->
    let sink = Sink(callback = (value: Measurement) -> read(value) + extra);
    let callback = sink.callback;
    callback(item).
pub check(): Bool ->
    from_box({name: "sample", count: 7}) == 7 and from_local({name: "sample", count: 7}, 3) == 10.
"#]);
}

#[test]
fn chained_named_alias_calls_preserve_the_script_result() {
    let syntax = crate::terlan_syntax::parse_script_as_syntax_output(
        r#"
increment(value: Int): Int -> value + 1.
let callback = increment;
let invoke = callback;
invoke(41).
"#,
        "script.Aliases",
    )
    .unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let core = crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved);
    let modules = super::super::NativeModule::lower_application(&[&core]).unwrap();
    let main = modules[0]
        .functions
        .iter()
        .find(|f| f.name == "main")
        .unwrap();
    assert_eq!(main.return_type, super::super::NativeType::Int);
}

#[test]
fn function_alias_respects_a_shadowing_parameter() {
    super::super::source_constructor_test::check_sources(&[r#"
module sample.Shadowed.
adjust(value: Int): Int -> value + 2.
plus_one(value: Int): Int -> value + 1.
apply(adjust: (Int) -> Int, value: Int): Int ->
    let invoke = adjust;
    invoke(value).
pub check(): Bool -> apply(plus_one, 41) == 42.
"#]);
}

#[test]
fn filtered_comprehension_captures_projected_generic_tuple_member() {
    super::super::source_constructor_test::check_sources(&[r#"
module projected_key.
import std.collections.List.{List}.
type Key[T] = {Atom["stored_key"], id: Int, data: T}.
struct Box[T] { #key: Key[T] }.
struct Item { key: Int }.
(box: Box[T]) select(items: List[Item]): List[Item] ->
    let id = case box.#key { Key(value, _) -> value };
    [item | item <- items, item.key == id].
pub check(): Bool ->
    let box = Box { #key: Key(7, "data") };
    case box.select([Item(key = 4), Item(key = 7)]) {
        [item] -> item.key == 7;
        _ -> false
    }.
"#]);
}

#[test]
fn structural_callback_fields_keep_named_targets_and_lexical_captures() {
    super::super::source_constructor_test::check_sources(&[r#"
module sample.StoredCallbacks.
import std.collections.List.
import std.core.Option.{Option, Some, None}.
type Entry = {name: String, read: (Int) -> Int}.
add(value: Int): Int -> value + 2.
named(): Entry -> {name: "named", read: add}.
append(entries: List[Entry], amount: Int): List[Entry] ->
    entries.concat([{name: "sum", read: (x: Int) -> x + amount}]).
optional(amount: Int): Option[Entry] ->
    Some({name: "extra", read: (x: Int) -> x + amount}).
invoke(entry: Entry): Int ->
    let f = entry.read;
    f(3).
pub check(): Bool ->
    when { [first, second] <- append([named()], 7); Some(third) <- optional(12) }
    else { _ -> false };
    invoke(first) == 5 and invoke(second) == 10 and invoke(third) == 15.
"#]);
}

#[test]
fn returned_record_callback_captures_both_lexical_scopes() {
    super::super::source_constructor_test::check_sources(&[r#"
module sample.ReturnedCallback.
type Entry = {name: String, read: (Int) -> Int}.
factory(offset: Int): (Int) -> Entry ->
    (amount: Int) -> {name: "sum", read: ((x: Int) -> x + amount + offset)}.
pub check(): Bool ->
    let construct = factory(2);
    let stored = construct(5);
    let invoke = stored.read;
    invoke(3) == 10.
"#]);
}
