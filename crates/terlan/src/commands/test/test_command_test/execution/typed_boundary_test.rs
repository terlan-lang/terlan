//! Exercise typed VM calls and reject mismatched actor messages before execution.
use super::*;
use std::fmt::Write as _;

const PRELUDE: &str = r#"module probe.BoundaryTest.
import std.collections.List.
import std.core.Option.{None, Option, Some}.
import std.core.Result.{Err, Ok, Result}.
import std.vm.Agent.{AgentCommand}.
import std.vm.GenServer.{GenServerCommand, ServerRef}.
import std.vm.Task.{Task, TaskCommand}.
import std.vm.{Agent, GenServer, Message, Process, Task}.
pub struct Parcel { code: Int, label: String }.
"#;

// Use distinct states so returning a type witness or a stale value fails.
const VALUES: &[(&str, &str, &str)] = &[
    ("Int", "7", "9"),
    ("String", r#""seven""#, r#""nine""#),
    ("Bool", "true", "false"),
    ("Float", "7.25", "9.5"),
    ("{Int, String}", r#"{7, "seven"}"#, r#"{9, "nine"}"#),
    ("List[Int]", "[7, 11]", "[]"),
    ("Option[String]", r#"Some("seven")"#, "None"),
    ("Result[List[Int], String]", "Ok([7, 11])", r#"Err("nine")"#),
    (
        "Parcel",
        r#"Parcel {code: 7, label: "seven"}"#,
        r#"Parcel {code: 9, label: "nine"}"#,
    ),
    ("List[Option[Int]]", "[Some(7), None]", "[None, Some(9)]"),
];

fn values() -> String {
    let mut source = PRELUDE.to_owned();
    for (i, (ty, first, second)) in VALUES.iter().enumerate() {
        writeln!(
            source,
            "first_{i}(): {ty} -> {first}.\nsecond_{i}(): {ty} -> {second}."
        )
        .unwrap();
    }
    source
}

fn service_program() -> String {
    let mut source = values();
    for (i, (ty, ..)) in VALUES.iter().enumerate() {
        let server = 900 + i;
        let agent = 920 + i;
        let task = 940 + i;
        writeln!(source, r#"
pub spawn_{server}(): Unit -> GenServer.serve[{ty}](first_{i}()).
pub spawn_{agent}(): Unit -> Agent.serve[{ty}](second_{i}()).
pub spawn_{task}(): Unit -> Task.serve[{ty}](first_{i}()).

@test
pub server_{i}(): Bool ->
    let worker = Process.entry[GenServerCommand[{ty}]]({server}).spawn();
    let service = ServerRef(worker, second_{i}());
    let initial = service.call(1, second_{i}());
    let next = service.call(2, first_{i}());
    _ <- service.cast(second_{i}());
    _ <- Process.yield_now();
    let last = service.stop(3);
    initial == first_{i}() and next == second_{i}() and last == second_{i}().

@test
pub agent_{i}(): Bool ->
    let worker = Process.entry[AgentCommand[{ty}]]({agent}).spawn();
    let cell = Agent.start[{ty}](worker, first_{i}());
    let initial = cell.get(1);
    let previous = cell.get_and_update(2, second_{i}());
    let changed = cell.get(3);
    _ <- cell.cast(first_{i}());
    let last = cell.get(4);
    _ <- cell.stop(5);
    initial == first_{i}() and previous == first_{i}() and changed == second_{i}() and last == first_{i}().

@test
pub task_{i}(): Bool ->
    let worker = Process.entry[TaskCommand[{ty}]]({task}).spawn();
    let job = Task(worker, second_{i}());
    _ <- job.monitor();
    let reply = job.result(1);
    _ <- job.cancel();
    reply == first_{i}().

@test
pub lifecycle_{i}(): Bool ->
    let peer = Process.entry[TaskCommand[{ty}]]({task}).spawn_detached();
    _ <- peer.link();
    let watch = peer.monitor();
    let resource = Process.resource_kind[{ty}]({task}).acquire();
    _ <- Process.yield_now();
    let unwatched = watch.demonitor();
    let unlinked = peer.unlink();
    let released = resource.release();
    let job = Task(peer, second_{i}());
    let reply = job.result(1);
    _ <- job.cancel();
    unwatched and unlinked and released and reply == first_{i}().

@test
pub mailbox_{i}(): Bool ->
    let me = Process.current[{ty}]();
    _ <- me.send(Message.wrap[{ty}](first_{i}()));
    _ <- me.send(Message.wrap[{ty}](second_{i}()));
    _ <- Process.yield_now();
    let selected = Process.receive_where[{ty}]((item: {ty}) -> item == second_{i}()).unwrap();
    let remaining = Process.receive[{ty}]().unwrap();
    selected == second_{i}() and remaining == first_{i}().
"#).unwrap();
    }
    source
}

fn envelope_program(rows: std::ops::Range<usize>) -> String {
    let mut source = values();
    for i in rows {
        for (j, (right, ..)) in VALUES.iter().enumerate() {
            let ty = format!("{{{}, {right}}}", VALUES[i].0);
            writeln!(
                source,
                r#"
@test
pub envelope_{i}_{j}(): Bool ->
    let me = Process.current[{ty}]();
    let before = {{first_{i}(), second_{j}()}};
    let later = {{second_{i}(), first_{j}()}};
    _ <- me.send(Message.wrap[{ty}](before));
    _ <- me.send(Message.wrap[{ty}](later));
    _ <- Process.yield_now();
    let selected = Process.receive_where[{ty}]((item: {ty}) -> item == later).unwrap();
    let remaining = Process.receive[{ty}]().unwrap();
    selected == later and remaining == before.
"#
            )
            .unwrap();
        }
    }
    source
}

fn callback_program() -> String {
    let mut source = values();
    source.push_str("pub convert[A, B](value: A, callback: (A) -> B): B -> callback(value).\n");
    for (i, (ty, ..)) in VALUES.iter().enumerate() {
        for j in 0..VALUES.len() {
            writeln!(source, r#"
@test
pub callback_{i}_{j}(): Bool ->
    let left = convert(first_{i}(), (item: {ty}) -> if {{ item == first_{i}() -> first_{j}(); _ -> second_{j}() }});
    let right = convert(second_{i}(), (item: {ty}) -> if {{ item == first_{i}() -> first_{j}(); _ -> second_{j}() }});
    left == first_{j}() and right == second_{j}().
"#).unwrap();
        }
    }
    source
}

// A single constructor can infer a narrower type than a stored value.
// Exercise this in the same image as callbacks that use the full union.
fn literal_values() -> Vec<(&'static str, &'static str, &'static str)> {
    let mut literals = VALUES.to_vec();
    literals[5] = ("List[Int]", "[7, 11]", "[9, 15]");
    literals[6] = ("Option[Int]", "Some(7)", "Some(9)");
    literals[7] = ("Result[Int, String]", "Ok(7)", "Ok(9)");
    literals[9] = ("List[Option[Int]]", "[Some(7)]", "[Some(9)]");
    literals
}

fn literal_callback_program(outputs: &[(&str, &str)]) -> String {
    let mut source = PRELUDE.to_owned();
    source.push_str("pub convert[A, B](value: A, callback: (A) -> B): B -> callback(value).\n");
    for (i, (ty, x, y)) in literal_values().iter().enumerate() {
        for (j, (first, second)) in outputs.iter().enumerate() {
            writeln!(
                source,
                r#"
@test
pub literal_{i}_{j}(): Bool ->
    let left = convert({x}, (item: {ty}) -> if {{ item == {x} -> {first}; _ -> {second} }});
    let right = convert({y}, (item: {ty}) -> if {{ item == {x} -> {first}; _ -> {second} }});
    left == {first} and right == {second}.
"#
            )
            .unwrap();
        }
    }
    source
}

fn execute(source: String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("BoundaryTest.terl");
    let formatted = crate::terlan_syntax::format_validated_source_module(&source)
        .expect("generated source must parse and format");
    fs::write(&path, formatted).unwrap();
    crate::commands::test::language_feature_full_coverage_test::check_type_suite(&path);
}

#[test]
fn actor_services_preserve_managed_payloads() {
    execute(service_program());
}

#[test]
fn selective_receive_preserves_every_ordered_payload_pair() {
    // Bound the number of distinct receive_where and select_message instances per image.
    for start in (0..VALUES.len()).step_by(4) {
        execute(envelope_program(start..(start + 4).min(VALUES.len())));
    }
}

#[test]
fn generic_callbacks_preserve_every_input_and_output_pair() {
    execute(callback_program());
    let outputs = literal_values()
        .into_iter()
        .map(|(_, first, second)| (first, second))
        .collect::<Vec<_>>();
    execute(literal_callback_program(&outputs));
}

#[test]
fn callbacks_join_disjoint_constructor_branches() {
    // No named function supplies the output type. Both branch orders must
    // restore the same discriminants, including under a collection.
    for (first, second) in [
        ("Some(7)", "None"),
        ("Ok(7)", r#"Err("nine")"#),
        ("[Some(7)]", "[None]"),
        ("[Ok(7)]", r#"[Err("nine")]"#),
    ] {
        execute(literal_callback_program(&[
            (first, second),
            (second, first),
        ]));
    }
}

#[test]
fn tagged_inputs_use_the_full_domain_of_named_and_inline_callbacks() {
    execute(
        r#"module probe.BoundaryTest.
import std.collections.List.
import std.core.Option.{Option, Some}.
import std.core.Result.{Ok, Result}.
convert[A, B](value: A, callback: (A) -> B): B -> callback(value).
present(value: Option[Int]): Bool -> value == Some(7).
@test
pub named(): Bool -> convert(Some(7), present).
@test
pub inline_result(): Bool -> convert(Ok(7), (item: Result[Int, String]) -> item == Ok(7)).
@test
pub nested(): Bool -> convert([Some(7)], (items: List[Option[Int]]) -> items == [Some(7)]).
@test
pub reversed(): Bool -> convert([Some(9)], (items: List[Option[Int]]) -> [Some(7)] != items).
"#
        .to_owned(),
    );
}

#[test]
fn specialized_trait_methods_keep_the_qualified_owner_in_coverage() {
    execute(
        r#"module probe.BoundaryTest.
pub trait Payload[T] { (value: T) payload(): T. }.
pub impl Payload for T { (value: T) payload(): T -> value. }.
recover[T](value: Payload[T]): T -> value.payload().
@test
pub received(): Bool -> recover({"saved", 7}) == {"saved", 7}.
"#
        .to_owned(),
    );
}

#[test]
fn mailbox_rejects_each_mismatched_message_type_at_its_send_site() {
    use crate::terlan_hir::{
        checked_in_std_interfaces_for_module, resolve_syntax_module_output_with_interfaces,
    };
    use crate::terlan_syntax::parse_module_as_syntax_output;
    use crate::terlan_typeck::{type_check_syntax_module_output, DiagSeverity};

    let mut source = values();
    let mut rejected = Vec::new();
    for (i, (receiver, ..)) in VALUES.iter().enumerate() {
        for (j, (message, ..)) in VALUES.iter().enumerate() {
            let start = source.len();
            writeln!(source, "pub send_{i}_{j}(): Unit -> Process.current[{receiver}]().send(Message.wrap[{message}](first_{j}())).").unwrap();
            if i != j {
                rejected.push(start..source.len());
            }
        }
    }
    let syntax = parse_module_as_syntax_output(&source).unwrap();
    let imports = checked_in_std_interfaces_for_module(&syntax);
    let module = resolve_syntax_module_output_with_interfaces(&syntax, &imports).module;
    let errors = type_check_syntax_module_output(&syntax, &module)
        .into_iter()
        .filter(|diagnostic| matches!(diagnostic.severity, DiagSeverity::Error))
        .collect::<Vec<_>>();
    assert_eq!(errors.len(), rejected.len(), "{errors:?}");
    for line in rejected {
        assert!(
            errors.iter().any(|error| {
                line.contains(&error.span.start) && error.message.contains("send")
            }),
            "missing send rejection for {}",
            &source[line]
        );
    }
}
