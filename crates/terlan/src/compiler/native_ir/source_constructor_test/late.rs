use super::*;

#[test]
fn contextual_option_identity_survives_nested_cases_and_record_storage() {
    check_sources(&[
        r#"
module contextual_option_identity.
import contextual_option_identity.Evidence.make_evidence.
import std.core.Option.{None, Some}.
import std.core.Result.{Err, Ok}.
import contextual_option_identity.Evidence.{Evidence}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
pub struct Holder { latest: Option[Evidence] }.
score(warm: Bool): Option[Int] ->
    if { warm -> Some(1); true -> None }.
build(warm: Bool, accepted: Bool): Result[Holder, Int] ->
    let evidence = case score(warm) {
        None -> None;
        Some(_) -> case make_evidence(accepted) {
            Err(_) -> None;
            Ok(value) -> Some(value)
        }
    };
    if {
        warm and evidence == None -> Err(2);
        true -> Ok(Holder {latest: evidence})
    }.
pub check(): Bool ->
    case build(false, true) {
        Ok(holder) -> case holder.latest { None -> true; Some(_) -> false };
        Err(_) -> false
    }
        and case build(true, false) { Err(2) -> true; _ -> false }
        and case build(true, true) {
            Ok(holder) -> case holder.latest {
                Some(evidence) -> evidence.value == 42;
                None -> false
            };
            Err(_) -> false
        }.
"#,
        r#"
module contextual_option_identity.Evidence.
import std.core.Result.{Err, Ok}.
import std.core.Result.{Result}.
pub struct Evidence { value: Int }.
pub make_evidence(accepted: Bool): Result[Evidence, Int] ->
    if { accepted -> Ok(Evidence {value: 42}); true -> Err(1) }.
"#,
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn contextual_option_identity_survives_nested_cases_and_direct_return() {
    check_sources(&[
        r#"
module contextual_option_direct_return.
import std.core.Option.{None, Some}.
import std.core.Option.{Option}.
pub struct Evidence { value: Int }.
sample(): Option[Evidence] ->
    let evidence = case true {
        false -> None;
        true -> case false {
            false -> Some(Evidence {value: 7});
            true -> None
        }
    };
    evidence.
pub check(): Bool -> sample() == Some(Evidence {value: 7}).
"#,
        include_str!("../../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn restored_mixed_union_bodies_are_managed_beside_generic_aggregate_results() {
    let modules = check_sources_with_core_mutator(
        &[
            r#"
module mixed_union_result.
import mixed_union_result.Failure.{ConfigMismatch, DetailedFailure}.
import mixed_union_result.Transition.
import std.core.Result.{Err, Ok}.
import mixed_union_result.Failure.{Failure}.
import mixed_union_result.Transition.{Transition}.
import std.core.Result.{Result}.
pub struct Model { config: Int }.
pub struct State { config: Int, value: Int }.
pub struct Observation { value: Int }.
pub (model: Model) observe(
    state: State,
): Result[Transition[State, Observation], Failure] ->
    if {
        state.config != model.config -> Err(ConfigMismatch());
        true -> Ok(Transition(state, State {config: state.config, value: 42}, Observation {value: 7}))
    }.
fail_detail(): Result[Transition[State, Observation], Failure] -> Err(DetailedFailure(42)).
pub check(): Bool ->
    (case Model {config: 1}.observe(State {config: 2, value: 0}) {
        Err(ConfigMismatch()) -> true;
        _ -> false
    }) and (case Model {config: 1}.observe(State {config: 1, value: 0}) {
        Ok(transition) -> transition.current.value == 42 and transition.observation.value == 7;
        _ -> false
    }) and (case fail_detail() {
        Err(DetailedFailure(code)) -> code == 42;
        _ -> false
    }).
"#,
            r#"
module mixed_union_result.Failure.
pub type ConfigMismatchTag = Atom["config_mismatch"].
pub type InvalidModelTag = Atom["invalid_model"].
pub type InvalidStateTag = Atom["invalid_state"].
pub type InvalidInputTag = Atom["invalid_input"].
pub type ObservationRejectedTag = Atom["observation_rejected"].
pub type TransitionRejectedTag = Atom["transition_rejected"].
pub type DetailTag = Atom["detail"].
pub type Failure =
      InvalidModelTag
    | InvalidStateTag
    | InvalidInputTag
    | ConfigMismatchTag
    | ObservationRejectedTag
    | TransitionRejectedTag
    | {DetailTag, Int}.
pub constructor ConfigMismatch {
    (): Failure -> ConfigMismatchTag
}.
pub constructor DetailedFailure {
    (code: Int): Failure -> {DetailTag, code}
}.
"#,
            r#"
module mixed_union_result.Transition.
pub struct Transition[State, Observation] {
    previous: State,
    current: State,
    observation: Observation,
}.
pub constructor Transition[State, Observation] {
    (previous: State, current: State, observation: Observation): Transition[State, Observation] ->
        Transition {previous: previous, current: current, observation: observation}
}.
"#,
            include_str!("../../../../../../std/core/Result.terl"),
        ],
        |cores| {
            for core in cores {
                for constructor in &mut core.constructors {
                    constructor.physical_body = None;
                }
            }
        },
    );
    let variants = modules
        .iter()
        .flat_map(|module| &module.managed_layouts)
        .filter_map(|encoded| {
            crate::runtime::native_image::managed::decode_aggregate_layout(encoded)
                .ok()
                .and_then(|descriptor| descriptor.variant_name().map(str::to_string))
        })
        .collect::<Vec<_>>();
    for expected in ["Config_mismatch", "Detail"] {
        assert!(
            variants.iter().any(|variant| variant == expected),
            "missing physical mixed-union variant {expected}: {variants:?}"
        );
    }
}

#[test]
fn source_constructor_retains_explicit_empty_and_enclosing_type_arguments() {
    let modules = check_sources(&[r#"
module constructor_explicit_empty.
import std.collections.List.
pub type Items[T] = List[T].
pub constructor Items[T] {
    (...values: T): Items[T] -> values
}.
empty[T](): Items[T] -> Items[T]().
pub check(): Bool -> Items[Int]().length() == 0 and Items[String]().length() == 0
    and empty[Int]().length() == 0 and empty[String]().length() == 0.
"#]);
    let collections = modules
        .iter()
        .flat_map(|module| &module.managed_collections)
        .map(|encoded| {
            crate::runtime::native_image::managed::decode_collection_layout(encoded)
                .expect("decode retained collection type")
                .canonical_type()
                .to_string()
        })
        .collect::<Vec<_>>();
    for expected in ["List(Int)", "List(String)"] {
        assert!(
            collections.iter().any(|ty| ty == expected),
            "{expected}: {collections:?}"
        );
    }
}

#[test]
fn source_constructor_explicit_type_arguments_reach_default_arguments() {
    check_source(
        r#"
module constructor_explicit_defaults.
import std.collections.List.
pub type Items[T] = List[T].
pub constructor Items[T] {
    (values: List[T] = []): Items[T] -> values
}.
pub check(): Bool -> Items[Int]().length() == 0 and Items[String]().length() == 0.
"#,
    );
}

#[test]
fn imported_constructor_retains_explicit_provider_type_arguments() {
    check_sources(&[
        r#"
module constructor_explicit_import.
import std.collections.List.
import sample.Provider.{Items, Element}.
pub check(): Bool -> Items[Element]().length() == 0 and Items[String]().length() == 0.
"#,
        r#"
module sample.Provider.
import std.collections.List.
pub struct Element { value: Int }.
pub type Items[T] = List[T].
pub constructor Items[T] {
    (...values: T): Items[T] -> values
}.
"#,
    ]);
}

#[test]
fn transparent_constructor_retains_explicit_empty_payload_type() {
    check_source(
        r#"
module constructor_explicit_alias.
import std.collections.List.
pub type Wrapped[T] = {Atom["wrapped"], values: List[T]}.
empty[T](): Wrapped[T] -> Wrapped[T]([]).
pub check(): Bool ->
    (case Wrapped[Int]([]) { Wrapped(values) -> values.length() == 0 })
    and (case Wrapped[String]([]) { Wrapped(values) -> values.length() == 0 })
    and (case empty[String]() { Wrapped(values) -> values.length() == 0 }).
"#,
    );
}

#[test]
fn struct_constructor_retains_explicit_empty_payload_type() {
    let modules = check_sources(&[r#"
module constructor_explicit_struct.
import std.collections.List.
pub struct Wrapped[T] { values: List[T] }.
empty[T](): Wrapped[T] -> Wrapped[T](values = []).
count[T](value: Wrapped[T]): Int -> value.values.length().
pub check(): Bool -> Wrapped[Int](values = []).values.length() == 0
    and count[Int](empty[Int]()) == 0 and count[String](empty[String]()) == 0.
"#]);
    let layouts = modules
        .iter()
        .flat_map(|module| &module.managed_layouts)
        .map(|encoded| {
            crate::runtime::native_image::managed::decode_aggregate_layout(encoded)
                .expect("decode concrete struct")
                .canonical_type()
                .to_string()
        })
        .collect::<Vec<_>>();
    for expected in [
        "Apply(constructor_explicit_struct.Wrapped;Int)",
        "Apply(constructor_explicit_struct.Wrapped;String)",
    ] {
        assert!(
            layouts.iter().any(|ty| ty == expected),
            "{expected}: {layouts:?}"
        );
    }
}

#[test]
fn source_constructor_executes_its_body() {
    check_source(
        r#"
module constructor_body.
pub type Adjusted = Int.
pub constructor Adjusted {
    (value: Int): Adjusted -> value + 2
}.
pub check(): Bool -> Adjusted(40) == 42.
"#,
    );
}

#[test]
fn private_alias_and_struct_constructors_retain_local_representation() {
    check_source(
        r#"
module private_constructor_representations.
import std.collections.List.
type Hidden = Int.
constructor Hidden { (value: Int): Hidden -> value + 2 }.
type Items[T] = List[T].
constructor Items[T] { (...values: T): Items[T] -> values }.
struct Boxed[T] { values: List[T] }.
pub check(): Bool -> Hidden(40) == 42 and Items[String]().length() == 0
    and Boxed[Int](values = []).values.length() == 0.
"#,
    );
}

#[test]
fn source_constructor_executes_defaults() {
    check_source(
        r#"
module constructor_defaults.
pub type Adjusted = Int.
pub constructor Adjusted {
    (value: Int = 20, extra: Int = 22): Adjusted -> value + extra
}.
pub check(): Bool -> Adjusted() == 42 and Adjusted(30) == 52 and Adjusted(30, 12) == 42.
"#,
    );
}

#[test]
fn source_constructor_retains_generic_body() {
    check_source(
        r#"
module constructor_generic.
pub type Identity[T] = T.
pub constructor Identity[T] {
    (value: T): Identity[T] -> value
}.
pub check(): Bool -> Identity(42) == 42 and Identity(true).
"#,
    );
}

#[test]
fn source_constructor_packs_variadic_arguments() {
    check_source(
        r#"
module constructor_variadic.
import std.collections.List.
pub type Count = Int.
pub constructor Count {
    (...values: Int): Count -> values.length() + 2
}.
pub check(): Bool -> Count() == 2 and Count(10, 20, 30) == 5.
"#,
    );
}

#[test]
fn source_constructor_uses_internal_struct_initializer() {
    check_source(
        r#"
module constructor_struct.
pub struct Value { number: Int }.
pub constructor Value {
    (input: Int): Value -> Value(number = input + 2)
}.
pub check(): Bool -> Value(40).number == 42.
"#,
    );
}

#[test]
fn source_constructor_orders_named_arguments() {
    check_source(
        r#"
module constructor_named.
pub type Difference = Int.
pub constructor Difference {
    (left: Int, right: Int = 2): Difference -> left - right
}.
pub check(): Bool -> Difference(right = 8, left = 50) == 42 and Difference(left = 44) == 42.
"#,
    );
}

fn check_source(source: &str) {
    check_sources(&[source]);
}

#[test]
fn imported_constructor_reaches_private_provider_helpers() {
    check_sources(&[
        r#"
module constructor_import.
import sample.Provider.{Adjusted}.
pub check(): Bool -> Adjusted(extra = 2, value = 40) == 42 and Adjusted(40) == 42.
"#,
        r#"
module sample.Provider.
pub type Adjusted = Int.
offset(value: Int, extra: Int): Int -> value + extra.
pub constructor Adjusted {
    (value: Int, extra: Int = 2): Adjusted -> offset(value, extra)
}.
"#,
    ]);
}

#[test]
fn source_constructor_body_can_suspend() {
    check_source(
        r#"
module constructor_yield.
import std.vm.Process.
pub type Adjusted = Int.
pub constructor Adjusted {
    (value: Int): Adjusted -> let _yielded = Process.yield_now(); value + 2
}.
pub check(): Bool -> Adjusted(40) == 42.
"#,
    );
}

#[test]
fn source_constructor_clauses_use_checked_arity() {
    check_source(
        r#"
module constructor_overload.
pub type Adjusted = Int.
pub constructor Adjusted {
    (value: Int): Adjusted -> value + 2;
    (value: Bool, extra: Int): Adjusted -> if { value -> extra; true -> 0 }
}.
pub check(): Bool -> Adjusted(40) == 42 and Adjusted(true, 42) == 42 and Adjusted(false, 42) == 0.
"#,
    );
}

#[test]
fn source_constructor_retains_empty_generic_vararg_context() {
    check_source(
        r#"
module constructor_empty.
import std.collections.List.
pub type Items[T] = List[T].
pub constructor Items[T] {
    (...values: T): Items[T] -> values
}.
integers(): Items[Int] -> Items().
pub check(): Bool -> integers().length() == 0 and Items(1, 2).length() == 2.
"#,
    );
}

#[test]
fn source_constructor_infers_phantom_union_argument_from_result_context() {
    check_sources(&[
        r#"
module constructor_phantom_union_test.
import sample.phantom.Failure.{GeneralFailure}.
import std.core.Result.{Err}.
import sample.phantom.Failure.{Failure}.
import std.core.Result.{Result}.
pub trait Provider[Source, Value, Reason] {
    (source: Source) failure_code(): Reason.
}.
pub type TestReason: Int = UNAVAILABLE = 7.
pub struct NumberProvider implements Provider[Int, TestReason] {}.
pub constructor NumberProvider { (): NumberProvider -> NumberProvider {} }.
pub (source: NumberProvider) failure_code(): TestReason -> TestReason.UNAVAILABLE.
run[Source: Provider[Value, Reason], Value, Reason](source: Source, fallback: Value, reason: Reason): Result[Value, Failure[Reason]] ->
    Err(GeneralFailure(42)).
pub check(): Bool ->
    let result = run(NumberProvider(), 0, TestReason.UNAVAILABLE);
    result == Err(GeneralFailure(42))
        and case result {
            Err(GeneralFailure(code)) -> code == 42;
            _ -> false
        }.
"#,
        r#"
module sample.phantom.Failure.
pub type SpecificTag = Atom["specific"].
pub type GeneralTag = Atom["general"].
pub type Failure[Reason] = {SpecificTag, Reason} | {GeneralTag, Int}.
pub constructor GeneralFailure[Reason] {
    (code: Int): Failure[Reason] -> {GeneralTag, code}
}.
"#,
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn missing_source_constructor_body_is_not_a_layout_fallback() {
    let syntax = parse_module_as_syntax_output(
        "module missing_constructor. pub type Adjusted = Int. pub constructor Adjusted { (value: Int): Adjusted -> value + 2 }. pub check(): Bool -> Adjusted(40) == 42."
    ).expect("parse constructor");
    let interfaces = checked_in_std_interfaces_for_module(&syntax);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let mut core = lower_syntax_module_output_to_core(&syntax, &resolved);
    core.functions.retain(|function| function.name == "check");
    let error = NativeModule::lower_application(&[&core])
        .expect_err("missing body must fail before linking");
    assert!(
        error.contains("error[native_ir.constructor_body]"),
        "{error}"
    );
}

#[test]
fn generic_constructor_infers_struct_initializer_arguments() {
    check_source(
        r#"
module constructor_struct_arguments.
import std.collections.List.
pub struct Entry { value: Int }.
pub type Items[T] = List[T].
pub constructor Items[T] {
    (...values: T): Items[T] -> values
}.
pub check(): Bool -> Items[Entry](Entry(value = 42)).length() == 1.
"#,
    );
}

#[test]
fn result_recursively_registers_concrete_generic_nominal_payload() {
    let modules = check_sources(&[
        r#"
module generic_result_payload.
import std.core.Result.{Ok}.
import std.core.Result.{Result}.
pub struct Transition[State, Observation] {
    state: State,
    observation: Observation,
}.
pub constructor Transition[State, Observation] {
    (state: State, observation: Observation): Transition[State, Observation] ->
        Transition {state: state, observation: observation}
}.
pub (transition: Transition[State, Observation]) state(): State -> transition.state.
pub (transition: Transition[State, Observation]) observation(): Observation ->
    transition.observation.
pub struct State { count: Int }.
pub struct Observation { value: Int }.
produce(): Result[Transition[State, Observation], Int] ->
    Ok(Transition(State {count: 1}, Observation {value: 2})).
pub check(): Bool ->
    case produce() {
        Ok(transition) ->
            transition.state().count == 1 and transition.observation().value == 2;
        _ -> false
    }.
"#,
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
    let semantic_types = modules
        .iter()
        .flat_map(|module| &module.managed_layouts)
        .map(|encoded| {
            crate::runtime::native_image::managed::decode_aggregate_layout(encoded)
                .expect("decode managed layout")
                .canonical_type()
                .to_string()
        })
        .collect::<Vec<_>>();
    assert!(semantic_types.iter().any(|semantic| {
        semantic.contains("generic_result_payload.State")
            && semantic.contains("generic_result_payload.Observation")
    }));
    assert!(
        semantic_types
            .iter()
            .all(|semantic| !semantic.contains("Named(State)")
                && !semantic.contains("Named(Observation)")),
        "open generic layout leaked into image metadata: {semantic_types:#?}"
    );
}

#[test]
fn provider_local_intrinsic_calls_use_the_registered_operation() {
    check_source(
        r#"
module std.collections.List.
pub length(values: List[Int]): Int -> 0.
pub check(): Bool -> length([10, 20, 30]) == 3.
"#,
    );
}

pub(in crate::compiler::native_ir) fn checked_provider(
    source: &str,
) -> crate::terlan_typeck::CoreModule {
    let syntax = parse_module_as_syntax_output(source).expect("parse library provider");
    let interfaces = checked_in_std_interfaces_for_module(&syntax);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    lower_syntax_module_output_to_core(&syntax, &resolved)
}

#[test]
fn loaded_primitive_providers_do_not_execute_receiver_placeholder_bodies() {
    check_sources(&[
        r#"
module loaded_string_primitives.
import std.core.String.
import std.core.Option.{Some, None}.
import std.core.Option.
clean(value: String): String -> value.trim().
from_option(value: Option[String]): String ->
    case value { Some(text) -> text.trim(); None -> "" }.
pub check(): Bool ->
    clean("  direct  ") == "direct"
        and from_option(Some("  pattern  ")) == "pattern"
        and from_option(None) == "".
"#,
        include_str!("../../../../../../std/core/String.terl"),
        include_str!("../../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn imported_constructor_named_defaults_preserve_declared_slots() {
    check_sources(&[
        r#"
module constructor_defaults.App.
import constructor_defaults.Values.{Packet as Envelope}.
pub check(): Bool ->
    let packet = Envelope(headers = ["custom"]);
    let reordered = Envelope(headers = ["other"], mode = "explicit");
    packet.mode == "default" and packet.headers == ["custom"]
        and reordered.mode == "explicit" and reordered.headers == ["other"].
"#,
        r#"
module constructor_defaults.Values.
pub struct Packet { mode: String, headers: List[String] }.
pub constructor Packet {
    (mode: String = "default", headers: List[String] = []): Packet ->
        Packet {mode: mode, headers: headers}
}.
"#,
    ]);
}

#[test]
fn positional_delegation_runs_the_other_constructor_before_field_initialization() {
    check_sources(&[
        r#"
module example.Consumer.
import example.Provider.Envelope.
pub check(): Bool ->
    let value = Envelope(37);
    value.data == 37 and value.count == 6 and Envelope(42, 8).count == 9.
"#,
        r#"
module example.Provider.
pub struct Envelope[T] { data: T, count: Int }.
pub constructor Envelope[T] {
    (data: T): Envelope[T] -> Envelope(data, 5);
    (data: T, count: Int): Envelope[T] -> Envelope(count = count + 1, data = data)
}.
"#,
    ]);
}

#[test]
fn explicit_constructor_arguments_follow_binders_before_callback_results() {
    check_sources(&[
        r#"
module example.Consumer.
import example.Provider.Target.
pub struct Row { number: Int }.
read(n: Int): Row -> Row(number = n + 1).
pub check(): Bool ->
    let target = Target[String, Bool, Row](read, "scope", true);
    let decode = target.read;
    target.enabled and target.scope == "scope" and decode(41).number == 42.
"#,
        r#"
module example.Provider.
pub struct Target[S, K, R] { read: (Int) -> R, scope: S, enabled: K }.
pub constructor Target[S, K, R] {
    (read: (Int) -> R, scope: S, enabled: K): Target[S, K, R] ->
        Target {read: read, scope: scope, enabled: enabled}
}.
"#,
    ]);
}

#[test]
fn stored_branches_keep_mixed_union_layout_in_struct_fields() {
    check_sources(&[r#"
module stored_branch.
pub type ValueReady = {Atom["value_ready"], value: Int}.
pub type RetryAt = {Atom["retry_at"], time: Int}.
pub type Closed.
pub type Status = ValueReady | RetryAt | Closed.
pub struct Entry { state: Status }.
entry(tag: Int): Entry ->
    let state = case tag { 1 -> RetryAt(9); 2 -> ValueReady(7); _ -> Closed };
    Entry(state = state).
named_entry(ready: Bool): Entry ->
    let state = if { ready -> ValueReady(4); _ -> Closed };
    Entry {state: state}.
pub check(): Bool ->
    entry(0).state == Closed and entry(1).state == RetryAt(9)
        and entry(2).state == ValueReady(7) and named_entry(true).state == ValueReady(4)
        and named_entry(false).state == Closed.
"#]);
}

#[test]
fn empty_delegation_executes_the_selected_constructor_in_native_code() {
    check_sources(&[include_str!(
        "../../../../../../tests/language/ConstructorDelegationTest.terl"
    )]);
}
