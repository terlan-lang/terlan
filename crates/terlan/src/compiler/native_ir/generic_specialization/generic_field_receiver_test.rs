use super::super::source_constructor_test::{check_sources, checked_source_cores};
use super::super::NativeModule;

/// A projected generic field must retain its concrete receiver arguments.
#[test]
fn generic_field_receiver_chain_specializes_and_executes() {
    check_sources(&[
        r#"
module tf4.Check.
import tf4.Batch.{Batch}.
import tf4.Execution.{Execution}.
import tf4.State.{State}.
pub check(): Bool ->
    let execution = Execution(7);
    let state = State(11, execution);
    let batch = Batch(state);
    batch.latest_sequence() == 7.
"#,
        r#"
module tf4.Execution.
pub struct Execution { sequence: Int }.
pub constructor Execution {
    (sequence: Int): Execution -> Execution {sequence: sequence}
}.
pub (execution: Execution) latest_sequence(): Int -> execution.sequence.
"#,
        r#"
module tf4.State.
import type tf4.Execution.{Execution}.
pub struct State[StrategyState] {
    strategy_state: StrategyState,
    execution: Execution,
}.
pub constructor State[StrategyState] {
    (strategy_state: StrategyState, execution: Execution): State[StrategyState] ->
        State {strategy_state: strategy_state, execution: execution}
}.
pub (state: State[StrategyState]) execution_state(): Execution -> state.execution.
"#,
        r#"
module tf4.Batch.
import type tf4.State.{State}.
pub struct Batch[StrategyState] { state: State[StrategyState] }.
pub constructor Batch[StrategyState] {
    (state: State[StrategyState]): Batch[StrategyState] -> Batch {state: state}
}.
pub (batch: Batch[StrategyState]) latest_sequence(): Int ->
    batch.state.execution_state().latest_sequence().
"#,
    ]);
}

/// A let-bound trait result must shadow the same-named trait operation while
/// generic constructor arguments are inferred.
#[test]
fn let_bound_trait_result_remains_a_value_in_generic_constructor() {
    check_sources(&[
        r#"
module receiver_result.Check.
import receiver_result.Contract.{ObservationContract}.
import receiver_result.Observation.{Observation}.
import receiver_result.State.{State}.
import receiver_result.Timestamp.{Timestamp, value}.

pub start[ObservationValue, StrategyState, ExecutionState](
    first: ObservationValue,
    strategy_state: StrategyState,
    execution_state: ExecutionState,
)[ObservationContract[ObservationValue]]: State[StrategyState, ExecutionState] ->
    let observed_at = first.observed_at();
    State(strategy_state, execution_state, observed_at).

pub check(): Bool ->
    let observation = Observation(Timestamp(42));
    let direct = observation.observed_at();
    start(observation, 7, 9).timestamp().value() == direct.value().
"#,
        r#"
module receiver_result.Contract.
import type receiver_result.Timestamp.{Timestamp}.
pub trait ObservationContract[ObservationValue] {
    (observation: ObservationValue) observed_at(): Timestamp.
}.
"#,
        r#"
module receiver_result.Timestamp.
pub struct Timestamp { value: Int }.
pub constructor Timestamp {
    (value: Int): Timestamp -> Timestamp {value: value}
}.
pub (timestamp: Timestamp) value(): Int -> timestamp.value.
"#,
        r#"
module receiver_result.Observation.
import receiver_result.Contract.{ObservationContract}.
import type receiver_result.Timestamp.{Timestamp}.
pub struct Observation implements ObservationContract[Observation] {
    observed_at: Timestamp,
}.
pub constructor Observation {
    (observed_at: Timestamp): Observation -> Observation {observed_at: observed_at}
}.
pub (observation: Observation) observed_at(): Timestamp -> observation.observed_at.
"#,
        r#"
module receiver_result.State.
import type receiver_result.Timestamp.{Timestamp}.
pub struct State[StrategyState, ExecutionState] {
    strategy_state: StrategyState,
    execution_state: ExecutionState,
    observed_at: Timestamp,
}.
pub constructor State[StrategyState, ExecutionState] {
    (
        strategy_state: StrategyState,
        execution_state: ExecutionState,
        observed_at: Timestamp,
    ): State[StrategyState, ExecutionState] ->
        State {
            strategy_state: strategy_state,
            execution_state: execution_state,
            observed_at: observed_at,
        }
}.
pub (state: State[StrategyState, ExecutionState]) timestamp(): Timestamp ->
    state.observed_at.
"#,
    ]);
}

/// A typed VM receiver operation resolves after syntax lowering, so generic
/// specialization must still replace its source `native` marker with the
/// compiler-owned process intrinsic.
#[test]
fn receiver_process_send_specializes_to_vm_intrinsic() {
    let cores = checked_source_cores(&[
        r#"
module receiver_process_send.Check.
import std.vm.Process.{send}.
import type std.vm.Message.{Message}.
import type std.vm.Process.{Process}.
pub deliver(process: Process[Int], message: Message[Int]): Unit ->
    process.send(message).
"#,
        r#"
module std.vm.Message.
pub opaque type Message[T].
"#,
        r#"
module std.vm.Process.
import type std.vm.Message.{Message}.
pub opaque type Process[T].
pub trait ActorMessage[T] {
    (value: T) message(): T.
}.
pub impl ActorMessage[T] for T {
    (value: T) message(): T -> value.
}.
pub (process: Process[T]) send[T](message: Message[T])[ActorMessage[T]]: Unit ->
    native.
"#,
    ]);
    let modules = NativeModule::lower_application(&cores.iter().collect::<Vec<_>>())
        .expect("receiver process send native module");
    assert!(modules.iter().any(|module| {
        module.name == "receiver_process_send.Check"
            && module
                .functions
                .iter()
                .any(|function| function.source_function == "deliver")
    }));
}
