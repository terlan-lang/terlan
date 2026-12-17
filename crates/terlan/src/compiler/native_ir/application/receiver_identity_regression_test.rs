//! Imported receiver results and nested unions keep their nominal identity.

use crate::compiler::native_ir::source_constructor_test::check_sources;

#[test]
fn captured_callback_wins_over_an_unrelated_receiver_with_the_same_signature() {
    check_sources(&[
        r#"
module callback_scope.Consumer.
import callback_scope.Operands.{Operand}.
wrap(combine: (Operand, Int) -> Int): (Operand) -> Int ->
    (value: Operand) -> combine(value, 2).
pub check(): Bool ->
    let apply = wrap((left: Operand, right: Int) -> left.value + right);
    let value = Operand(value = 3);
    apply(value) == 5 and value.combine(2) == 6.
"#,
        r#"
module callback_scope.Operands.
pub struct Operand { value: Int }.
pub (left: Operand) combine(right: Int): Int -> left.value * right.
"#,
    ]);
}

#[test]
fn structural_generic_trait_receivers_execute_locally_and_across_modules() {
    check_sources(&[
        r#"
module structural_receiver.Consumer.
import structural_receiver.Provider.{Profile, Render}.
pub check(): Bool -> Profile("Imported").render() == "Imported".
"#,
        r#"
module structural_receiver.Provider.
pub struct Profile { title: String }.
pub constructor Profile { (title: String): Profile -> Profile {title: title} }.
pub trait Render[T] { (value: T) render(): String. }.
pub impl Render[T => {title: String}] for T {
    (value: T) render(): String -> value.title.
}.
"#,
    ]);
}

#[test]
fn distinct_nominal_trait_receivers_keep_their_providers() {
    check_sources(&[
        r#"
module receiver_provider.Consumer.
import receiver_provider.Left.{Left}.
import receiver_provider.Right.{Right}.
pub check(): Bool -> Left(1).compare(Right(2)).
"#,
        r#"
module receiver_provider.Contract.
pub trait Validate[T] { (value: T) validate(): Bool. }.
"#,
        r#"
module receiver_provider.Left.
import receiver_provider.Contract.{Validate}.
import receiver_provider.Right.{Right}.
pub struct Left implements Validate[Left] { value: Int }.
pub constructor Left { (value: Int): Left -> Left {value: value} }.
pub (left: Left) validate(): Bool -> left.value == 1.
pub (left: Left) compare(right: Right): Bool ->
    if {
        not left.validate() or not right.validate() -> false;
        true -> true
    }.
"#,
        r#"
module receiver_provider.Right.
import receiver_provider.Contract.{Validate}.
pub struct Right implements Validate[Right] { value: Int }.
pub constructor Right { (value: Int): Right -> Right {value: value} }.
pub (right: Right) validate(): Bool -> right.value == 2.
"#,
    ]);
}

#[test]
fn imported_generic_output_keeps_its_receiver_provider() {
    check_sources(&[
        r#"
module receiver_result.Consumer.
import receiver_result.Service.{dispatch}.
pub check(): Bool -> dispatch().emitted_output().target() == 42.
"#,
        r#"
module receiver_result.Dispatch.
pub struct Dispatch[Handler, Output] { handler: Handler, output: Output }.
pub constructor Dispatch[Handler, Output] {
    (handler: Handler, output: Output): Dispatch[Handler, Output] ->
        Dispatch {handler: handler, output: output}
}.
pub (dispatch: Dispatch[Handler, Output]) emitted_output(): Output -> dispatch.output.
"#,
        r#"
module receiver_result.Transition.
import receiver_result.Target.{Target}.
pub struct Transition[State] { state: State, target_value: Target }.
pub constructor Transition[State] {
    (state: State, target: Target): Transition[State] ->
        Transition {state: state, target_value: target}
}.
pub (transition: Transition[State]) target(): Int -> transition.target_value.value().
"#,
        r#"
module receiver_result.Target.
pub struct Target { amount: Int }.
pub constructor Target { (amount: Int): Target -> Target {amount: amount} }.
pub (target: Target) value(): Int -> target.amount.
"#,
        r#"
module receiver_result.Service.
import receiver_result.Dispatch.{Dispatch}.
import receiver_result.Target.{Target}.
import receiver_result.Transition.{Transition}.
import receiver_result.Dispatch.{Dispatch}.
import receiver_result.Transition.{Transition}.
pub dispatch(): Dispatch[Int, Transition[Bool]] ->
    Dispatch(7, Transition(true, Target(42))).
"#,
    ]);
}

#[test]
fn nested_imported_union_keeps_outer_receiver_identity() {
    check_sources(&[
        r#"
module nested_union.Consumer.
import nested_union.Inner.{Value}.
import nested_union.Outer.{Wrapped}.
pub check(): Bool -> Wrapped(Value(42)).payload() == 42.
"#,
        r#"
module nested_union.Inner.
pub type ValueTag = Atom["value"].
pub type EmptyTag = Atom["empty"].
pub type Inner = {ValueTag, Int} | EmptyTag.
pub constructor Value { (value: Int): Inner -> {ValueTag, value} }.
"#,
        r#"
module nested_union.Outer.
import nested_union.Inner.{ValueTag}.
import nested_union.Inner.{Inner}.
pub type WrappedTag = Atom["wrapped"].
pub type Outer = {WrappedTag, Inner}.
pub constructor Wrapped { (inner: Inner): Outer -> {WrappedTag, inner} }.
pub (outer: Outer) payload(): Int ->
    case outer {
        {WrappedTag, {ValueTag, value}} -> value;
        _ -> 0
    }.
"#,
    ]);
}

#[test]
fn closed_union_receiver_dispatches_payload_receivers() {
    check_sources(&[
        r#"
module closed_union.Consumer.
import closed_union.Action.{Dispatch, PermitRetry, RecordRejection}.
import closed_union.Command.{Command}.
import closed_union.Proof.{Proof}.
pub check(): Bool ->
    Dispatch(Command(42), 1).validate()
        and PermitRetry(Proof(7), 2).validate()
        and RecordRejection().validate().
"#,
        r#"
module closed_union.Contract.
pub trait Validate[T] { (value: T) validate(): Bool. }.
"#,
        r#"
module closed_union.Command.
import closed_union.Contract.{Validate}.
pub struct Command implements Validate[Command] { value: Int }.
pub constructor Command { (value: Int): Command -> Command {value: value} }.
pub (command: Command) validate(): Bool -> command.value > 0.
"#,
        r#"
module closed_union.Proof.
import closed_union.Contract.{Validate}.
pub struct Proof implements Validate[Proof] { value: Int }.
pub constructor Proof { (value: Int): Proof -> Proof {value: value} }.
pub (proof: Proof) validate(): Bool -> proof.value > 0.
"#,
        r#"
module closed_union.Action.
import closed_union.Contract.{Validate}.
import closed_union.Command.{Command}.
import closed_union.Proof.{Proof}.
pub type DispatchTag = Atom["dispatch"].
pub type RecordRejectionTag = Atom["record_rejection"].
pub type PermitRetryTag = Atom["permit_retry"].
pub type Action implements Validate[Action] =
      {DispatchTag, Command, Int}
    | RecordRejectionTag
    | {PermitRetryTag, Proof, Int}.
pub (action: Action) validate(): Bool ->
    case action {
        Dispatch(command, attempt) -> command.validate() and attempt > 0;
        RecordRejection() -> true;
        PermitRetry(proof, next_attempt) -> proof.validate() and next_attempt > 1
    }.
pub constructor Dispatch {
    (command: Command, attempt: Int): Action -> {DispatchTag, command, attempt}
}.
pub constructor RecordRejection { (): Action -> RecordRejectionTag }.
pub constructor PermitRetry {
    (proof: Proof, next_attempt: Int): Action -> {PermitRetryTag, proof, next_attempt}
}.
"#,
    ]);
}

#[test]
fn imported_validated_list_keeps_type_across_nested_option_case() {
    check_sources(&[
        r#"
module imported_list_option.Consumer.
import imported_list_option.Bar.{Bar}.
import imported_list_option.Instrument.{Instrument}.
import imported_list_option.Marker.{valid_bars}.
import std.collections.List.{List}.
pub check(): Bool ->
    valid_bars(
        [Bar(Instrument(7), 0, 10), Bar(Instrument(7), 1, 11)],
        Instrument(7),
        0,
    ).
"#,
        r#"
module imported_list_option.Contract.
pub trait Validate[T] { (value: T) validate(): Bool. }.
"#,
        r#"
module imported_list_option.Bar.
import imported_list_option.Timestamp.{Timestamp}.
import imported_list_option.Contract.{Validate}.
import imported_list_option.Instrument.{Instrument}.
import imported_list_option.Timestamp.{Timestamp}.
pub struct Bar implements Validate[Bar] {
    instrument: Instrument,
    sequence: Int,
    timestamp: Timestamp,
}.
pub constructor Bar {
    (instrument: Instrument, sequence: Int, timestamp: Int): Bar ->
        Bar {instrument: instrument, sequence: sequence, timestamp: Timestamp(timestamp)}
}.
pub (bar: Bar) validate(): Bool -> bar.sequence >= 0.
"#,
        r#"
module imported_list_option.Instrument.
import imported_list_option.Contract.{Validate}.
pub struct Instrument implements Validate[Instrument] { value: Int }.
pub constructor Instrument { (value: Int): Instrument -> Instrument {value: value} }.
pub (instrument: Instrument) validate(): Bool -> instrument.value >= 0.
"#,
        r#"
module imported_list_option.Timestamp.
pub struct Timestamp { value: Int }.
pub constructor Timestamp { (value: Int): Timestamp -> Timestamp {value: value} }.
"#,
        r#"
module imported_list_option.Marker.
import std.core.Option.{None, Option, Some}.
import imported_list_option.Bar.{Bar}.
import imported_list_option.Instrument.{Instrument}.
import std.collections.List.{List}.
pub checked_next(value: Int): Option[Int] -> Some(value + 1).
pub valid_bars(bars: List[Bar], instrument: Instrument, expected: Int): Bool ->
    case bars {
        [] -> true;
        [bar] ->
            bar.validate()
                and bar.instrument == instrument
                and bar.sequence == expected;
        [bar | remaining] ->
            bar.validate()
                and bar.instrument == instrument
                and bar.sequence == expected
                and (case remaining {
                    [] -> true;
                    [next | _tail] -> next.timestamp.value > bar.timestamp.value
                })
                and (case checked_next(expected) {
                    None -> false;
                    Some(next) -> valid_bars(remaining, instrument, next)
                })
    }.
"#,
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/collections/List.terl"),
    ]);
}
