use super::super::source_constructor_test::{check_sources, checked_source_cores};
use super::super::NativeModule;

#[test]
fn direct_generic_getter_keeps_the_receiver_and_coverage_boundary() {
    let source = r#"module inference.GenericReadTest.
struct Entry[T] { value: T }.
read[T](entry: Entry[T]): T -> entry.value.
pub check(): Bool ->
    read(Entry { value: 7 }) == 7 and read(Entry { value: "x" }) == "x".
"#;
    for (coverage, expected) in [(false, 0), (true, 2)] {
        let mut cores = checked_source_cores(&[source]);
        let mut budget = super::super::specialization_budget::SpecializationBudget::default();
        super::specialize_application_generics(&mut cores, &mut budget, false, coverage, None)
            .expect("specialize direct field reads");
        assert_eq!(budget.consumed(), expected);
    }
    check_sources(&[source]);
}

#[test]
fn overloaded_receivers_use_sequential_generator_bindings() {
    check_sources(&[r#"module inference.SequentialPathsTest.
import std.collections.List.
struct Entry { path: String }.
struct Folder { entries: List[Entry] }.
identity[T](value: T): T -> value.
(item: Entry) prefixed(prefix: String): Entry -> Entry(path = prefix + item.path).
(folder: Folder) prefixed(prefix: String): Folder ->
    Folder(entries = [item.prefixed(prefix) | item <- folder.entries]).
(item: Entry) visible(): Bool -> item.path != "".
(folder: Folder) visible(): Bool -> false.
flatten(folders: List[Folder]): List[String] ->
    [identity(item).prefixed("tmp/").path | folder <- folders, item <- folder.entries, item.visible()].
pub check(): Bool ->
    let folder = Folder(entries = [Entry(path = "a"), Entry(path = "b")]);
    let result = folder.prefixed("in/");
    flatten([result, Folder(entries = [Entry(path = "")])]) == ["tmp/in/a", "tmp/in/b"].
"#]);
}

#[test]
fn resource_callbacks_keep_comprehension_and_handler_captures() {
    check_sources(&[r#"module inference.ResourceCaptureTest.
import std.collections.List.
type Admission = { name: String, inspect: (Int) -> Bool }.
struct Route { name: String, handler: (Int) -> Int }.
struct Routes { entries: List[Route] }.
struct Resource { routes: Routes, filters: List[Admission] }.
trait Guard[G] {
    (guard: G) allows(value: Int): Bool.
}.
struct Limit { maximum: Int }.
impl Guard for Limit {
    (guard: Limit) allows(value: Int): Bool -> value <= guard.maximum.
}.
(resource: Resource) restrict(name: String, guard: Guard): Resource ->
    let matches = [route | route <- resource.routes.entries, route.name == name];
    when { false <- matches.is_empty() } else { _ -> resource };
    Resource(routes = resource.routes, filters = resource.filters.concat([
        {name: name, inspect: (value: Int) -> guard.allows(value)}
    ])).
wrap(route: Route, filters: List[Admission]): Route ->
    let checks = [item.inspect | item <- filters, item.name == route.name];
    when { [check] <- checks } else { _ -> route };
    let handle = route.handler;
    let dispatch = ((value: Int) -> if { check(value) -> handle(value); _ -> 0 });
    Route(name = route.name, handler = dispatch).
trait Mount[R] {
    (routes: R) mount(resource: Resource): R.
}.
impl Mount for Routes {
    (routes: Routes) mount(resource: Resource): Routes ->
        let filters = resource.filters;
        Routes(entries = routes.entries.concat([wrap(route, filters) | route <- resource.routes.entries])).
}.
add(value: Int): Int -> value + 1.
pub check(): Bool ->
    let routes = Routes(entries = [Route(name = "read", handler = add), Route(name = "write", handler = add)]);
    let resource = Resource(routes = routes, filters = []);
    let mounted = Routes(entries = []).mount(resource.restrict("write", Limit(maximum = 3)));
    when { [first, second] <- mounted.entries } else { _ -> false };
    let read = first.handler;
    let write = second.handler;
    read(4) == 5 and write(3) == 4 and write(4) == 0.
"#]);
}

#[test]
fn generic_decoder_constrains_callback_without_specializing_the_caller() {
    let consumer = r#"module inference.GenericInputTest.
import inference.Decoded.{Identify, Decode, process}.
type EditorAccess.
struct Editor { id: Int }.
struct InputDecoder[T] { value: T }.
struct Draft { revision: Int }.
impl Identify[Editor] for EditorAccess {
    (guard: EditorAccess) identify(key: Int): Editor -> Editor(id = key).
}.
impl Decode[T] for InputDecoder[T] {
    (input: InputDecoder[T]) decode(key: Int): T -> input.value.
}.
struct Endpoint[Input] { decoder: InputDecoder[Input] }.
(endpoint: Endpoint[Input]) handle[Guard, Actor](
    guard: Identify[Guard, Actor],
    action: (Actor, Input) -> String
): String ->
    process(guard, endpoint.decoder, 2, (actor, value) -> action(actor, value)).
respond(writer: String, editor: Editor, draft: Draft): String ->
    if { editor.id == 2 and draft.revision == 3 -> writer; _ -> "bad" }.
create(endpoint: Endpoint[Draft], writer: String): String ->
    endpoint.handle(EditorAccess, (editor, draft) -> respond(writer, editor, draft)).
pub check(): Bool ->
    let endpoint = Endpoint[Draft](decoder = InputDecoder[Draft](value = Draft(revision = 3)));
    create(endpoint, "yes") == "yes" and
        endpoint.handle(EditorAccess, (editor: Editor, draft: Draft) ->
            respond("ok", editor, draft)) == "ok" and
        endpoint.handle(EditorAccess, (editor, draft) ->
            if { editor.id == 2 and draft.revision == 3 -> "fields"; _ -> "bad" }) == "fields".
"#;
    let contract = r#"module inference.Decoded.
pub trait Identify[Guard, Actor] {
    (guard: Guard) identify(key: Int): Actor.
}.
pub trait Decode[Codec, Value] {
    (codec: Codec) decode(key: Int): Value.
}.
pub process[Guard, Actor, Codec, Value](
    guard: Identify[Guard, Actor],
    decoder: Decode[Codec, Value],
    key: Int, action: (Actor, Value) -> String
): String ->
    action(guard.identify(key), decoder.decode(key)).
"#;
    check_sources(&[consumer, contract]);
    let annotated = consumer.replace("(actor, value) ->", "(actor: Actor, value: Input) ->");
    check_sources(&[&annotated, contract]);
}

#[test]
fn nested_receiver_in_generic_argument_keeps_its_overload_family() {
    check_sources(&[
        r#"
module observer.Mapper.
import observer.Locks.{RowLock}.
pub struct Mapper { count: Int }.
pub struct Locked { lock: RowLock }.
pub (mapper: Mapper) observing(events: Int): Mapper ->
    Mapper(count = mapper.count + events).
pub (locks: Locked) observing(events: Int): Locked ->
    Locked(lock = locks.lock.observing(events)).
bind(value: Int): Mapper -> Mapper(count = value).
notify[T](mapper: Mapper, listener: T, emit: (T, Int) -> Int): Int ->
    emit(listener, mapper.count).
update[T](value: Int, listener: T, emit: (T, Int) -> Int): Int ->
    notify(bind(value).observing(3), listener, emit).
pub check(): Bool ->
    let locks = Locked(lock = RowLock(token = 5));
    let observed = locks.observing(2);
    update(4, 5, (listener, count) -> listener + count) == 12 and observed.lock.token == 7.
"#,
        r#"
module observer.Locks.
pub struct RowLock { token: Int }.
pub (lock: RowLock) observing(events: Int): RowLock ->
    RowLock(token = lock.token + events).
"#,
    ]);
}

#[test]
fn inferred_relationship_list_matches_concrete_provider_result() {
    check_sources(&[
        r#"
module relation.Check.
import std.collections.List.
import relation.Records.{Loaded, Relationship, Result, Ok, Err}.
type Events.
impl Relationship[Int, List[Int]] for Events {
    (provider: Events) load_related(key: Int): Result[List[Int], String] -> Ok([key, key + 1]).
}.
pub check(): Bool ->
    let record = Loaded(key = 3);
    case record.related(Events) { Ok([3, 4]) -> true; _ -> false }.
"#,
        r#"
module relation.Records.
pub type Ok[T] = {Atom["ok"], value: T}.
pub type Err[E] = {Atom["error"], reason: E}.
pub type Result[T, E] = Ok[T] | Err[E].
pub struct Loaded[Key] { key: Key }.
pub trait Relationship[Provider, Key, Related] {
    (provider: Provider) load_related(key: Key): Result[Related, String].
}.
pub (record: Loaded[Key]) related[Provider, Related](
    provider: Relationship[Provider, Key, Related],
): Result[Related, String] -> provider.load_related(record.key).
"#,
    ]);
}

/// A checked trait call must not inherit a same-named free function's result.
#[test]
fn trait_call_result_ignores_unrelated_same_named_helper() {
    check_sources(&[
        r#"
module trait_name.Check.
import trait_name.Resource.{Resource, Result, Ok, Err, Failure, apply}.
import trait_name.Storage.anchor.
pub type Fake.
pub impl Resource for Fake {
    (provider: Fake) rename(key: Int, revision: Int, title: Int): Result[Int, Failure] -> Ok(key + revision + title).
}.
pub check(): Bool -> apply(Fake) == 7 and anchor().
"#,
        r#"
module trait_name.Resource.
pub type Ok[T] = {Atom["ok"], value: T}.
pub type Err[E] = {Atom["error"], reason: E}.
pub type Result[T, E] = Ok[T] | Err[E].
pub type Failure.
pub trait Resource[Provider] {
    (provider: Provider) rename(key: Int, revision: Int, title: Int): Result[Int, Failure].
}.
pub apply[Provider](provider: Resource[Provider]): Int ->
    case provider.rename(1, 2, 3) { Ok(updated) -> updated + 1; Err(_) -> 0 }.
"#,
        r#"
module trait_name.Storage.
import trait_name.Resource.{Result, Ok, Err, Failure}.
rename(connection: Int, key: Int, revision: Int, title: Int): Result[Result[Int, Failure], Failure] -> Ok(Ok(1)).
pub anchor(): Bool -> case rename(0, 0, 0, 0) { Ok(Ok(1)) -> true; _ -> false }.
"#,
    ]);
}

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
import tf4.Execution.{Execution}.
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
import tf4.State.{State}.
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

pub start[ObservationValue: ObservationContract, StrategyState, ExecutionState](
    first: ObservationValue,
    strategy_state: StrategyState,
    execution_state: ExecutionState,
): State[StrategyState, ExecutionState] ->
    let observed_at = first.observed_at();
    State(strategy_state, execution_state, observed_at).

pub check(): Bool ->
    let observation = Observation(Timestamp(42));
    let direct = observation.observed_at();
    start(observation, 7, 9).timestamp().value() == direct.value().
"#,
        r#"
module receiver_result.Contract.
import receiver_result.Timestamp.{Timestamp}.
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
import receiver_result.Timestamp.{Timestamp}.
pub struct Observation implements ObservationContract {
    observed_at: Timestamp,
}.
pub constructor Observation {
    (observed_at: Timestamp): Observation -> Observation {observed_at: observed_at}
}.
pub (observation: Observation) observed_at(): Timestamp -> observation.observed_at.
"#,
        r#"
module receiver_result.State.
import receiver_result.Timestamp.{Timestamp}.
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
import std.vm.Message.{Message}.
import std.vm.Process.{Process}.
pub deliver(process: Process[Int], message: Message[Int]): Unit ->
    process.send(message).
"#,
        r#"
module std.vm.Message.
pub opaque type Message[T].
"#,
        r#"
module std.vm.Process.
import std.vm.Message.{Message}.
pub opaque type Process[T].
pub trait ActorMessage[T] {
    (value: T) message(): T.
}.
pub impl ActorMessage for T {
    (value: T) message(): T -> value.
}.
@target.vm {process_mailbox: true}
@compiler.intrinsic
pub (process: Process[T]) send[T: ActorMessage](message: Message[T]): Unit.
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

#[test]
fn generic_readers_survive_forwarding_and_paired_invocation() {
    check_sources(&[r#"module inference.CapturedReaders.
struct Rule[T] { #decode: (Int, String) -> T }.
constructor Rule[T] {
    (reader: (Int, String) -> T): Rule[T] -> Rule { #decode: reader }
}.
read_list[T](read: (Int, String) -> T, input: Int, path: String): List[T] ->
    [read(input, path), read(input + 1, path)].
(rule: Rule[T]) list(): Rule[List[T]] ->
    let decode = rule.#decode;
    Rule[List[T]]((input: Int, path: String) -> read_list[T](decode, input, path)).
(rule: Rule[T]) combine[U, V](other: Rule[U], build: (T, U) -> V): Rule[V] ->
    let left = rule.#decode;
    let right = other.#decode;
    Rule[V]((input: Int, path: String) -> build(left(input, path), right(input, path))).
(rule: Rule[T]) read(input: Int, path: String): T ->
    let decode = rule.#decode;
    decode(input, path).
pub check(): Bool ->
    let offset = 10;
    let number = Rule[Int]((input: Int, _path: String) -> input + offset);
    let label = Rule[String]((_input: Int, path: String) -> path + "!");
    let combined = number.combine(label, (value: Int, text: String) -> {value, text});
    number.list().read(3, "") == [13, 14]
        and combined.read(7, "sku") == {17, "sku!"}
        and combined.list().read(8, "id") == [{18, "id!"}, {19, "id!"}].
"#]);
}
