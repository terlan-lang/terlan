//! Explicit generic arguments are semantic inputs, including return-only types.

use crate::terlan_hir::{
    checked_in_std_interfaces_for_module, resolve_syntax_module_output_with_interfaces,
};
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::{lower_syntax_module_output_to_core, type_check_syntax_module_output};

use super::native_object_test_support::{
    assert_managed_native_object_invocations, NativeObjectInvocation,
};
use super::{emit_native_application_object, status, NativeModule};

#[test]
fn generic_lists_retain_closed_atom_variants() {
    check_generic_execution(
        r#"
module generic_atom_lists.
import std.collections.List.
pub type Left = Atom["left"].
pub type Right = Atom["right"].
pub type Choice = Left | Right.
pub type Gen[T] = {Atom["gen"], List[T]}.
elements[T](items: List[T]): Gen[T] -> {Atom["gen"], items}.
accept_first[T](generator: Gen[T], predicate: (T) -> Bool): Bool ->
    case generator { {_tag, [first | _rest]} -> predicate(first); _ -> false }.
accepts(value: Choice): Bool -> value == Left or value == Right.
pub mixed_atoms(): Bool -> accept_first(elements([Left, Right, Left]), (value) -> value == Left).
pub reversed_atoms(): Bool -> accept_first(elements([Right, Left]), (value) -> value == Right).
pub named_callback(): Bool -> accept_first(elements([Right, Left]), accepts).
"#,
        &["mixed_atoms", "reversed_atoms", "named_callback"],
        false,
    );
}

#[test]
fn generic_unit_callbacks_accept_the_expanded_singleton_type() {
    check_generic_execution(
        r#"
module generic_unit_callbacks.
import std.core.Unit.
pub type Finished = std.core.Unit.
invoke[T](value: T, callback: (T) -> Finished): Finished -> callback(value).
same[T](left: T, right: T): Bool -> left == right.
finish(value: Int): Finished -> Unit.
pub unit_callback(): Bool -> same(invoke(7, (_value) -> Unit), finish(7)).
pub unit_identity(): Bool -> same(Unit, finish(7)) and same(finish(7), Unit).
pub literal_identity(): Bool -> same(Atom["unit"], finish(7)).
"#,
        &["unit_callback", "unit_identity", "literal_identity"],
        false,
    );
}

#[test]
fn explicit_generic_return_parameters_keep_distinct_union_layouts() {
    let source = r#"
module explicit_generic_results.
import std.collections.List.
pub type Ok[T] = {Atom["ok"], value: T}.
pub type Err[E] = {Atom["error"], reason: E}.
pub type Result[T, E] = Ok[T] | Err[E].
wrap[T, E](value: T): Result[T, E] -> Ok(value).
nested[T, E](value: T): Result[T, E] -> wrap[T, E](value).
integer_results(): List[Result[Int, Int]] -> [wrap[Int, Int](7)].
string_results(): List[Result[Int, String]] -> [wrap[Int, String](7)].
pub integer_case(): Bool -> case wrap[Int, Int](7) { Ok(value) -> value == 7; Err(_reason) -> false }.
pub string_case(): Bool -> case wrap[Int, String](7) { Ok(value) -> value == 7; Err(_reason) -> false }.
pub nested_case(): Bool -> case nested[Int, String](7) { Ok(value) -> value == 7; Err(_reason) -> false }.
pub list_cases(): Bool -> integer_results().length() == 1 and string_results().length() == 1.
"#;
    check_generic_execution(
        source,
        &["integer_case", "string_case", "nested_case", "list_cases"],
        true,
    );
}

#[test]
fn contextual_return_only_parameters_keep_distinct_union_layouts() {
    check_generic_execution(
        r#"
module contextual_generic_results.
import std.collections.List.
pub type None = std.core.Option.None.
pub type Some[T] = {Atom["some"], value: T}.
pub type Option[T] = None | Some[T].
missing[Payload](): Option[Payload] -> None.
integers(): List[Option[Int]] -> [missing()].
strings(): List[Option[String]] -> [missing()].
generic[T](value: T): List[Option[T]] -> [missing(), Some(value)].
pub integer_case(): Bool -> integers().length() == 1 and generic(7).length() == 2.
pub string_case(): Bool -> strings().length() == 1 and generic("text").length() == 2.
"#,
        &["integer_case", "string_case"],
        false,
    );
}

#[test]
fn return_context_and_argument_types_jointly_close_generic_results() {
    check_generic_execution(
        r#"
module mixed_generic_witnesses.
pub type Ok[T] = {Atom["ok"], value: T}.
pub type Err[E] = {Atom["error"], reason: E}.
pub type Outcome[T, E] = Ok[T] | Err[E].
reject[T, E](reason: E): Outcome[T, E] -> Err(reason).
as_int(reason: String): Outcome[Int, String] -> reject(reason).
as_bool(reason: String): Outcome[Bool, String] -> let message = reason; reject(message).
choose(choice: Bool, reason: String): Outcome[Int, String] ->
    if { choice -> reject(reason); true -> Ok(7) }.
match_choice(choice: Bool, reason: String): Outcome[Int, String] ->
    case choice { true -> reject(reason); false -> Ok(7) }.
pub integer_case(): Bool -> case as_int("bad") { Err(reason) -> reason == "bad"; _ -> false }.
pub boolean_case(): Bool -> case as_bool("other") { Err(reason) -> reason == "other"; _ -> false }.
pub branch_case(): Bool -> case choose(true, "branch") { Err(reason) -> reason == "branch"; _ -> false }.
pub match_case(): Bool -> case match_choice(true, "match") { Err(reason) -> reason == "match"; _ -> false }.
"#,
        &["integer_case", "boolean_case", "branch_case", "match_case"],
        false,
    );
}

#[test]
fn typed_empty_collections_keep_their_witness_through_generic_calls() {
    check_generic_execution(
        r#"
module empty_generic_arguments.
import std.collections.List.
pub type Gen[T] = {Atom["gen"], List[T]}.
elements[T](values: List[T]): Gen[T] -> {Atom["gen"], values}.
empty_binary(): Gen[Binary] -> elements(List[Binary]()).
empty_integer(): Gen[Int] -> elements(List[Int]()).
empty_binding(): Gen[Binary] -> let values = List[Binary](); elements(values).
sample[T](generator: Gen[T]): List[T] -> case generator { {_tag, values} -> values }.
pub check(): Bool -> sample(empty_binary()).length() == 0 and sample(empty_integer()).length() == 0 and sample(empty_binding()).length() == 0.
"#,
        &["check"],
        false,
    );
}

#[test]
fn escaping_generic_callbacks_keep_structural_result_witnesses() {
    check_generic_execution(
        r#"
module structural_generic_callbacks.
import std.collections.List.
map_values[T, U](values: List[T], transform: (T) -> U): List[U] ->
    case values {
        [] -> [];
        [head | tail] -> [transform(head) | map_values(tail, transform)]
    }.
pub check(): Bool ->
    map_values([1, 2], (age) -> {name: "user", age: age})
        == [{name: "user", age: 1}, {name: "user", age: 2}].
"#,
        &["check"],
        false,
    );
}

#[test]
fn generic_record_callbacks_retain_callable_parameters() {
    check_generic_execution(
        r#"
module generic_record_callbacks.
pub struct Handler[T] { run: (T, () -> Int) -> Int, }.
invoke[T](value: T, callback: () -> Int): Int -> callback().
handler[T](captured: T): Handler[T] ->
    Handler {run: ((value, callback) ->
        if { value == captured -> invoke(value, callback); true -> 0 })}.
answer(): Int -> 42.
pub check(): Bool ->
    let callbacks = handler(7);
    callbacks.run(7, answer) == 42
        and callbacks.run(8, answer) == 0.
"#,
        &["check"],
        false,
    );
}

#[test]
fn nested_generic_record_fields_wait_for_concrete_layouts() {
    check_generic_execution(
        r#"
module nested_generic_record_fields.
pub struct Inner[T] { value: T }.
pub struct Outer[T] { inner: Inner[T] }.
wrap(value: Int): Outer[Int] -> Outer { inner: Inner { value: value } }.
pub check(): Bool -> wrap(42).inner.value == 42.
"#,
        &["check"],
        false,
    );
}

#[test]
fn inferred_list_of_call_results_retains_its_collection_schema() {
    check_generic_execution(
        r#"
module inferred_generic_results.
import std.collections.List.
pub type None = std.core.Option.None.
pub type Some[T] = {Atom["some"], value: T}.
pub type Option[T] = None | Some[T].
present(value: Int): Option[Int] -> Some(value).
pub list_case(): Bool ->
    let values = [present(7)];
    values.length() == 1.
"#,
        &["list_case"],
        false,
    );
}

fn check_generic_execution(source: &str, entries: &[&str], explicit: bool) {
    let syntax = parse_module_as_syntax_output(source).expect("parse generic returns");
    let interfaces = checked_in_std_interfaces_for_module(&syntax);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let (diagnostics, receiver_calls) =
        crate::terlan_typeck::checked_receiver_calls::capture(|| {
            type_check_syntax_module_output(&syntax, &resolved)
        });
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let core = receiver_calls.lower(|| lower_syntax_module_output_to_core(&syntax, &resolved));
    let contract = core.contract_text();
    if explicit {
        assert!(contract.contains("Call(wrap[Int,Int];"), "{contract}");
        assert!(contract.contains("Call(wrap[Int,String];"), "{contract}");
    }
    let modules =
        NativeModule::lower_application(&[&core]).expect("lower explicit generic returns");
    let object = emit_native_application_object(&core.module, &modules)
        .expect("emit explicit generic returns");
    let invocations = entries
        .iter()
        .map(|name| NativeObjectInvocation {
            export_id: modules
                .iter()
                .flat_map(|module| &module.functions)
                .find(|function| function.name == *name)
                .expect("entry")
                .export_id,
            arguments: vec![],
            expected_status: status::OK,
            expected_result: Some(1),
        })
        .collect::<Vec<_>>();
    assert_managed_native_object_invocations(&core.module, &modules, &object, &invocations);
}

#[test]
fn complementary_list_alternatives_retain_one_managed_layout() {
    check_generic_execution(
        r#"
module samples.Strikes.
import std.collections.List.{List}.
import std.core.Option.{Option, Some, None}.
uniform[A](n: Int, item: A, xs: List[A]): List[A] ->
    if { n == 0 -> xs; _ -> uniform(n - 1, item, [item | xs]) }.
matches(xs: List[Option[Float]]): Bool ->
    case xs { [Some(x), None] -> x == 1.0; _ -> false }.
pub inferred(): Bool ->
    let locked = uniform(1, None, []);
    let strikes = uniform(1, Some(1.0), locked);
    matches(strikes).
pub structural(): Bool ->
    let locked = uniform(1, None, []);
    let strikes = uniform(1, if { true -> Some(1.0); _ -> None }, locked);
    matches(strikes).
"#,
        &["inferred", "structural"],
        false,
    );
}
