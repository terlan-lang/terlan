//! Verify dispatch against the actual trait owner and its bound arguments.
use super::*;

/// Concrete implementations select by checked parameters, not declaration order.
#[test]
fn concrete_trait_calls_select_distinct_typed_bodies() {
    let mut modules = vec![core(
        r#"
module app.TraitChoice.
pub trait Score[T] { (value: T) score(): Int. }.
pub impl Score for Bool { (_value: Bool) score(): Int -> 11. }.
pub impl Score for Int { (value: Int) score(): Int -> value + 7. }.
pub integer(value: Int): Int -> value.score().
pub boolean(value: Bool): Int -> value.score().
"#,
    )];
    let serialized = serde_json::to_string(&modules[0]).expect("serialize trait metadata");
    modules[0] = serde_json::from_str(&serialized).expect("restore trait metadata");
    let original = modules.clone();
    assert!(modules[0]
        .contract_text()
        .contains("trait_method=app.TraitChoice.Score.score"));
    crate::compiler::native_ir::application::mutable_receivers::resolve_typed_mutable_receiver_calls(&mut modules)
        .expect("resolve concrete trait receivers");
    resolve_typed_overloads(&mut modules).expect("select concrete trait bodies");
    for (name, ty) in [("integer", CoreType::Int), ("boolean", CoreType::Bool)] {
        let target = direct_call_target(&modules[0], name);
        let implementation = modules[0]
            .functions
            .iter()
            .find(|function| function.name == target)
            .expect("selected implementation exists");
        assert_eq!(implementation.params[0].core_ty.as_ref(), Some(&ty));
    }
    let native = NativeModule::lower_application(&original.iter().collect::<Vec<_>>())
        .expect("lower typed trait dispatch through the complete application pipeline");
    let object =
        crate::compiler::native_ir::emit_native_application_object("trait_choice", &native)
            .expect("emit trait dispatch object");
    use crate::compiler::native_ir::native_object_test_support::{
        assert_managed_native_object_invocations, NativeObjectInvocation,
    };
    let invocations =
        [("integer", 35, 42), ("boolean", 1, 11)].map(|(name, argument, expected)| {
            let export = native
                .iter()
                .flat_map(|module| &module.functions)
                .find(|function| function.name == name)
                .expect("native trait caller");
            NativeObjectInvocation {
                export_id: export.export_id,
                arguments: vec![argument],
                expected_status: crate::compiler::native_ir::status::OK,
                expected_result: Some(expected),
            }
        });
    assert_managed_native_object_invocations("trait-choice", &native, &object, &invocations);
}

/// Receiver targets distinguish implementations while keeping interfaces non-callable.
#[test]
fn explicit_trait_targets_select_return_only_implementations_after_pruning() {
    let syntax = parse_module_as_syntax_output(
        r#"
module app.ExplicitTrait.
pub trait Default[T] { (witness: T) value(): T. }.
pub impl Default for Int { (_witness: Int) value(): Int -> 42. }.
pub impl Default for Bool { (_witness: Bool) value(): Bool -> true. }.
pub impl Default for Float { (_witness: Float) value(): Float -> 3.5. }.
pub integer(): Int -> 0.value().
pub boolean(): Bool -> false.value().
"#,
    )
    .expect("parse explicit trait targets");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let module = lower_syntax_module_output_to_core(&syntax, &resolved);
    let serialized = serde_json::to_string(&module).expect("serialize explicit trait arguments");
    let mut cores =
        vec![serde_json::from_str(&serialized).expect("restore explicit trait arguments")];
    crate::compiler::native_ir::application::mutable_receivers::resolve_typed_mutable_receiver_calls(&mut cores)
        .expect("resolve receiver targets before pruning");
    resolve_typed_overloads(&mut cores).expect("select receiver implementations before pruning");
    crate::compiler::native_ir::prune_application_to_function_roots(
        &mut cores,
        &[
            ("app.ExplicitTrait".into(), "integer".into(), 0),
            ("app.ExplicitTrait".into(), "boolean".into(), 0),
        ],
    )
    .expect("retain both explicit implementation closures");
    assert_eq!(
        cores[0]
            .functions
            .iter()
            .filter(|function| function.trait_method.is_some())
            .count(),
        2,
        "an unreachable third implementation must not become an image root"
    );
    let native = NativeModule::lower_application(&cores.iter().collect::<Vec<_>>())
        .expect("lower explicit targets without value arguments");
    let object =
        crate::compiler::native_ir::emit_native_application_object("explicit-trait", &native)
            .expect("emit explicit trait object");
    use crate::compiler::native_ir::native_object_test_support::{
        assert_managed_native_object_invocations, NativeObjectInvocation,
    };
    let invocations = [("integer", 42), ("boolean", 1)].map(|(name, expected)| {
        let export = native
            .iter()
            .flat_map(|module| &module.functions)
            .find(|function| function.name == name)
            .expect("explicit caller");
        NativeObjectInvocation {
            export_id: export.export_id,
            arguments: vec![],
            expected_status: crate::compiler::native_ir::status::OK,
            expected_result: Some(expected),
        }
    });
    assert_managed_native_object_invocations("explicit-trait", &native, &object, &invocations);
}

/// Imported trait aliases preserve provider identity and public implementation visibility.
#[test]
fn imported_concrete_trait_alias_selects_its_owning_module() {
    use crate::terlan_hir::resolve_syntax_module_output_with_interfaces;
    let provider = core(
        r#"
module app.TraitProvider.
pub trait Score[T] { (value: T) score(): Int. }.
pub impl Score for Int { (value: Int) score(): Int -> value + 7. }.
"#,
    );
    let syntax = parse_module_as_syntax_output(
        r#"
module app.TraitConsumer.
import app.TraitProvider.{Score as Rating}.
pub run(value: Int): Int -> value.score().
pub explicit(value: Int): Int -> value.score().
"#,
    )
    .expect("parse imported trait alias");
    let interfaces = HashMap::from([(provider.module.clone(), provider.interface.clone())]);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let consumer = lower_syntax_module_output_to_core(&syntax, &resolved);
    let mut private_provider = provider.clone();
    for function in &mut private_provider.functions {
        if function.trait_method.is_some() {
            function.public = false;
        }
    }
    let error = NativeModule::lower_application(&[&private_provider, &consumer])
        .expect_err("private implementation must not cross module boundary");
    assert!(
        error.contains("native_ir.unsupported_application_function")
            && error.contains("RemoteCall(__receiver__:score"),
        "{error}"
    );
    let mut modules = vec![provider, consumer];
    crate::compiler::native_ir::application::mutable_receivers::resolve_typed_mutable_receiver_calls(&mut modules)
        .expect("resolve imported receiver implementation");
    resolve_typed_overloads(&mut modules).expect("select imported implementation");
    let implementation = modules[0]
        .functions
        .iter()
        .find(|function| function.trait_method.is_some())
        .expect("provider implementation");
    assert_eq!(
        direct_call_target(&modules[1], "run"),
        format!("app.TraitProvider.{}", implementation.name)
    );
    assert_eq!(
        direct_call_target(&modules[1], "explicit"),
        direct_call_target(&modules[1], "run")
    );
}

/// Imported declaration-site conformances remain executable across providers.
#[test]
fn imported_declaration_site_traits_dispatch_and_satisfy_bounds() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module multi.Consumer.
import multi.Contract.{First, Second}.
import multi.Value.{Value}.
call_first[T: First](value: T): Int -> value.first().
call_second[T: Second](value: T, increment: Int): Int ->
    value.second(increment).
pub check(): Bool ->
    let value = Value(4);
    value.first() == 4
        and value.second(3) == 7
        and value.first() == 4
        and value.second(3) == 7
        and call_first(value) == 4
        and call_second(value, 3) == 7.
"#,
        r#"
module multi.Contract.
pub trait First[T] { (value: T) first(): Int. }.
pub trait Second[T] { (value: T) second(increment: Int): Int. }.
"#,
        r#"
module multi.Value.
import multi.Contract.{First, Second}.
pub struct Value implements First, Second { number: Int }.
pub constructor Value { (number: Int): Value -> Value {number: number} }.
pub (value: Value) first(): Int -> value.number.
pub (value: Value) second(increment: Int): Int -> value.number + increment.
"#,
    ]);
}

/// Imported generic declaration-site owners retain their applied arguments.
#[test]
fn imported_generic_declaration_site_owner_dispatches() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module generic_owner.Consumer.
import generic_owner.Contract.{Validate}.
import generic_owner.Value.{Generic}.
import generic_owner.Contract.{Validate}.
validate_with[T: Validate](value: T): Bool -> value.validate().
pub check(): Bool ->
    let value = Generic(42);
    validate_with(value).
"#,
        r#"
module generic_owner.Contract.
pub trait Validate[T] { (value: T) validate(): Bool. }.
"#,
        r#"
module generic_owner.Value.
import generic_owner.Contract.{Validate}.
pub struct Generic[T] implements Validate { value: T }.
pub constructor Generic[T] { (value: T): Generic[T] -> Generic {value: value} }.
pub (value: Generic[T]) validate(): Bool -> true.
"#,
    ]);
}

/// Native monomorphization uses a declaration-site conformance to recover
/// call-local generic arguments that occur only in a bound and an earlier
/// constructor-pattern binding.
#[test]
fn imported_conformance_completes_native_output_only_generics() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module bound.Consumer.
import std.core.Option.{Some}.
import bound.Producer.{Producer}.
import bound.Model.{Model}.
import bound.Producer.{Producer}.
import std.core.Option.{Option}.
same[M: Producer[S], S](model: M, state: S): S -> state.
pub check(): Bool ->
    let model = Model();
    when { Some(initial) <- model.initial() } else {
        _ -> false
    };
    same(model, initial).value == 42.
"#,
        r#"
module bound.Producer.
import std.core.Option.{Option}.
pub trait Producer[M, S] {
    (model: M) initial(): Option[S].
}.
"#,
        r#"
module bound.Model.
import std.core.Option.{Some}.
import bound.Producer.{Producer}.
import std.core.Option.{Option}.
pub struct Model implements Producer[State] {}.
pub struct State { value: Int }.
pub constructor Model { (): Model -> Model {} }.
pub (model: Model) initial(): Option[State] -> Some(State {value: 42}).
"#,
        include_str!("../../../../../../std/core/Option.terl"),
    ]);
}

/// Declaration-site dispatch preserves the concrete managed return layout of
/// a generic trait method, including parameters used only by `Result`.
#[test]
fn imported_generic_trait_dispatch_preserves_result_layout() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module handler.Consumer.
import std.core.Result.{Ok}.
import handler.Contract.{Handler}.
import handler.Values.{Message, Output}.
import handler.Contract.{Handler}.
import handler.Values.{Message, Output}.
import std.core.Result.{Result}.
pub struct Implementation implements Handler[Message, Output, Int] {}.
pub constructor Implementation { (): Implementation -> Implementation {} }.
pub (implementation: Implementation) handle(message: Message): Result[Output, Int] ->
    Ok(Output(message.value())).
handle_with[Implementation: Handler[Message, Output, Failure], Message, Output, Failure](
    implementation: Implementation,
    message: Message,
): Result[Output, Failure] ->
    implementation.handle(message).
pub check(): Bool ->
    when { Ok(output) <- handle_with(Implementation(), Message(42)) } else {
        _ -> false
    };
    output.value() == 42.
"#,
        r#"
module handler.Contract.
import std.core.Result.{Result}.
pub trait Handler[Implementation, Message, Output, Failure] {
    (implementation: Implementation) handle(message: Message): Result[Output, Failure].
}.
"#,
        r#"
module handler.Values.
pub struct Message { value: Int }.
pub struct Output { value: Int }.
pub constructor Message { (value: Int): Message -> Message {value: value} }.
pub constructor Output { (value: Int): Output -> Output {value: value} }.
pub (message: Message) value(): Int -> message.value.
pub (output: Output) value(): Int -> output.value.
"#,
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

/// A concrete declaration-site producer must specialize its nested generic
/// result before a receiver projection feeds a second trait dispatch. Other
/// visible providers must not leave the projected payload binder open.
#[test]
fn imported_generic_result_projection_specializes_following_trait_dispatch() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module composed.Consumer.
import composed.Contract.{Decide, Stream}.
import composed.Provider.{Control, Input, Model, ModelState, Policy}.
import std.core.Result.{Err, Ok}.
pub check(): Bool ->
    case Model().observe(ModelState(1), Input(41)) {
        Err(_reason) -> false;
        Ok(transition) ->
            case Policy().transition(
                Control(0),
                transition.observation(),
            ) {
                Err(_reason) -> false;
                Ok(control) -> control.value() == 41
            }
    }.
"#,
        r#"
module composed.Contract.
import composed.Values.{Transition}.
import std.core.Result.{Result}.
pub trait Stream[Model, ModelState, Input, Observation, Failure] {
    (model: Model) observe(
        state: ModelState,
        input: Input,
    ): Result[Transition[ModelState, Observation], Failure].
}.
pub trait Decide[Policy, Control, Observation, Failure] {
    (policy: Policy) transition(
        control: Control,
        observation: Observation,
    ): Result[Control, Failure].
}.
"#,
        r#"
module composed.Values.
pub struct Transition[State, Observation] {
    state: State,
    observation: Observation,
}.
pub constructor Transition[State, Observation] {
    (state: State, observation: Observation): Transition[State, Observation] ->
        Transition {state: state, observation: observation}
}.
pub (transition: Transition[State, Observation]) observation(): Observation ->
    transition.observation.
"#,
        r#"
module composed.Provider.
import composed.Contract.
import composed.Values.{Transition}.
import std.core.Result.{Ok}.
import composed.Contract.{Decide, Stream}.
import composed.Values.{Transition}.
import std.core.Result.{Result}.
pub struct Model implements Stream[ModelState, Input, Observation, Int] {}.
pub struct ModelState { value: Int }.
pub struct Input { value: Int }.
pub struct Observation { value: Int }.
pub struct Policy implements Decide[Control, Observation, Int] {}.
pub struct Control { value: Int }.
pub constructor Model { (): Model -> Model {} }.
pub constructor ModelState { (value: Int): ModelState -> ModelState {value: value} }.
pub constructor Input { (value: Int): Input -> Input {value: value} }.
pub constructor Observation { (value: Int): Observation -> Observation {value: value} }.
pub constructor Policy { (): Policy -> Policy {} }.
pub constructor Control { (value: Int): Control -> Control {value: value} }.
pub (model: Model) observe(
    state: ModelState,
    input: Input,
): Result[Transition[ModelState, Observation], Int] ->
    Ok(Transition(state, Observation(input.value))).
pub (policy: Policy) transition(
    _control: Control,
    observation: Observation,
): Result[Control, Int] ->
    Ok(Control(observation.value)).
pub (control: Control) value(): Int -> control.value.
"#,
        r#"
module composed.OtherProvider.
import composed.Contract.
import composed.Values.{Transition}.
import std.core.Result.{Ok}.
import composed.Contract.{Decide, Stream}.
import composed.Values.{Transition}.
import std.core.Result.{Result}.
pub struct OtherModel implements Stream[OtherState, OtherInput, OtherObservation, Int] {}.
pub struct OtherState { value: Int }.
pub struct OtherInput { value: Int }.
pub struct OtherObservation { value: Int }.
pub struct OtherPolicy implements Decide[OtherControl, OtherObservation, Int] {}.
pub struct OtherControl { value: Int }.
pub (model: OtherModel) observe(
    state: OtherState,
    _input: OtherInput,
): Result[Transition[OtherState, OtherObservation], Int] ->
    Ok(Transition(state, OtherObservation {value: 0})).
pub (policy: OtherPolicy) transition(
    control: OtherControl,
    _observation: OtherObservation,
): Result[OtherControl, Int] ->
    Ok(control).
"#,
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

/// Generic provider binders cannot capture same-named helper output binders.
#[test]
fn imported_generic_provider_specializes_result_layout() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module generic_result.Consumer.
import generic_result.Contract.{Lookup}.
import generic_result.Provider.{Provider}.
import std.core.Result.{Ok}.
import generic_result.Contract.{Lookup}.
import generic_result.Provider.{Failure, Provider}.
import std.core.Result.{Result}.
resolve[ProviderType: Lookup[Value, FailureType], Value, FailureType](
    provider: ProviderType,
): Result[Value, FailureType] ->
    provider.lookup().
pub check(): Bool ->
    when { Ok(value) <- resolve(Provider(42)) } else {
        _ -> false
    };
    value == 42.
"#,
        r#"
module generic_result.Contract.
import std.core.Result.{Result}.
pub trait Lookup[ProviderType, Value, FailureType] {
    (provider: ProviderType) lookup(): Result[Value, FailureType].
}.
"#,
        r#"
module generic_result.Provider.
import generic_result.Contract.
import std.core.Result.{Ok}.
import generic_result.Contract.{Lookup}.
import std.core.Result.{Result}.
pub type Failure: Int = REJECTED = 0.
pub struct Provider[Value] implements Lookup[Value, Failure] {
    stored: Value,
}.
pub constructor Provider[Value] {
    (value: Value): Provider[Value] -> Provider {stored: value}
}.
pub (provider: Provider[Value]) lookup(): Result[Value, Failure] ->
    Ok(provider.stored).
"#,
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

/// Selecting a trait template must not bypass its generic argument constraints.
#[test]
fn explicit_generic_trait_method_checks_arguments_during_specialization() {
    let mut module = core(
        r#"
module app.GenericTrait.
pub trait Pair[T] { (receiver: T) first[A](left: A, right: A): A. }.
pub impl Pair for Int { (_receiver: Int) first(left: A, _right: A): A -> left. }.
pub run(): Int -> 0.first[Int](42, 43).
"#,
    );
    crate::compiler::native_ir::application::mutable_receivers::resolve_typed_mutable_receiver_calls(std::slice::from_mut(
        &mut module,
    ))
    .expect("resolve generic trait receiver");
    let native = NativeModule::lower_application(&[&module])
        .expect("specialize a uniquely selected trait method");
    let object =
        crate::compiler::native_ir::emit_native_application_object("generic-trait", &native)
            .expect("emit generic trait method");
    use crate::compiler::native_ir::native_object_test_support::{
        assert_managed_native_object_invocations, NativeObjectInvocation,
    };
    let export = native
        .iter()
        .flat_map(|module| &module.functions)
        .find(|function| function.name == "run")
        .expect("generic caller");
    assert_managed_native_object_invocations(
        "generic-trait",
        &native,
        &object,
        &[NativeObjectInvocation {
            export_id: export.export_id,
            arguments: vec![],
            expected_status: crate::compiler::native_ir::status::OK,
            expected_result: Some(42),
        }],
    );
    let mut invalid = module;
    let body = invalid
        .functions
        .iter_mut()
        .find(|function| function.name == "run")
        .and_then(|function| function.clauses.first_mut())
        .and_then(|clause| clause.body.core_expr.as_mut())
        .expect("generic call");
    let CoreExpr::Call { args, .. } = body else {
        panic!("expected direct trait call")
    };
    args[1] = CoreExpr::Atom("true".into());
    let error = NativeModule::lower_application(&[&invalid])
        .expect_err("inconsistent generic method arguments must fail closed");
    assert!(error.contains("native_ir.generic_"), "{error}");
}

/// Incomplete or contradictory concrete implementation inventories are not guessed.
#[test]
fn concrete_trait_calls_reject_wrong_types_and_duplicate_candidates() {
    let module = core(
        r#"
module app.TraitRejection.
pub trait Score[T] { (value: T) score(): Int. }.
pub impl Score for Int { (value: Int) score(): Int -> value. }.
pub run(value: Bool): Int -> value.score().
"#,
    );
    let error = NativeModule::lower_application(&[&module]).expect_err("wrong argument type");
    assert!(
        error.contains("native_ir.unsupported_application_function")
            && error.contains("RemoteCall(__receiver__:score"),
        "{error}"
    );
    let mut duplicate = module;
    let mut implementation = duplicate
        .functions
        .iter()
        .find(|function| function.trait_method.is_some())
        .expect("implementation")
        .clone();
    implementation.name.push_str("_duplicate");
    duplicate.functions.push(implementation);
    let run = duplicate
        .functions
        .iter_mut()
        .find(|function| function.name == "run")
        .expect("caller");
    run.params[0].core_ty = Some(CoreType::Int);
    let error =
        NativeModule::lower_application(&[&duplicate]).expect_err("ambiguous implementation");
    assert!(
        error.contains("native_ir.unsupported_application_function")
            && error.contains("RemoteCall(__receiver__:score"),
        "{error}"
    );
}
