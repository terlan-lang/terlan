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

#[test]
fn long_grouped_bindings_preserve_captures_and_first_failure() {
    let mut source = String::from(
        r#"module probe.BoundaryTest.
import std.core.Result.{Result, Ok, Err}.

pub struct Token { offset: Int, label: String }.

step(value: Int, stop: Int): Result[Int, Int] ->
    if { value >= stop -> Err(value); _ -> Ok(value + 1) }.

evaluate(stop: Int, token: Token): Int ->
    let base = token.offset;
    when {
        Ok(n1) <- step(base, stop)"#,
    );
    for index in 2..=134 {
        write!(
            source,
            ";\n        Ok(n{index}) <- step(n{}, stop)",
            index - 1
        )
        .unwrap();
    }
    source.push_str(
        r#"
    } else {
        Err(at) -> 0 - at
    };
    if { token.label == "kept" -> n134 + n1 + base; _ -> 0 }.

@test
pub ordered(): Bool ->
    let token = Token { offset: 2, label: "kept" };
    evaluate(500, token) == 141
        and evaluate(2, token) == -2
        and evaluate(65, token) == -65
        and evaluate(66, token) == -66
        and evaluate(130, token) == -130
        and evaluate(135, token) == -135.
"#,
    );
    execute(source);
}

/// The continuation returns Int even though its enclosing function returns Bool.
/// Its seed belongs to a case pattern outside the argument expression.
#[test]
fn nested_binding_continuations_keep_the_expression_result() {
    let mut source = String::from(
        r#"module probe.BoundaryTest.

import std.core.Option.{Some}.

equal(value: Int, expected: Int): Bool -> value == expected.

run(enabled: Bool): Bool ->
    if {
        enabled -> case Some(9) {
            Some(seed) -> equal(when {
                Some(x1) <- Some(seed)"#,
    );
    for index in 2..=134 {
        write!(
            source,
            ";\n                Some(x{index}) <- Some(x{} + 1)",
            index - 1
        )
        .unwrap();
    }
    source.push_str(
        r#"
            } else {
                _ -> -5
            };
            x134, 142);
            _ -> false
        };
        _ -> false
    }.

@test
pub nested(): Bool -> run(true).
"#,
    );
    execute(source);
}

/// Generic parameters with descriptive names cannot be recovered from their
/// spelling after outlining. Instantiate the same success path twice.
#[test]
fn binding_continuations_preserve_generic_contracts() {
    let mut source = String::from(
        r#"module probe.BoundaryTest.

import std.core.Option.{Option, Some, None}.

keep[Payload](value: Payload, stop: Int): Option[Payload] ->
    when {
        Some(n1) <- advance(0, stop)"#,
    );
    for index in 2..=134 {
        write!(
            source,
            ";\n        Some(n{index}) <- advance(n{}, stop)",
            index - 1
        )
        .unwrap();
    }
    source.push_str(
        r#"
    } else {
        _ -> None
    };
    if { n134 == 134 -> Some(value); _ -> None }.

advance(n: Int, stop: Int): Option[Int] ->
    if { n == stop -> None; _ -> Some(n + 1) }.

@test
pub keep_text(): Bool -> keep("marker", -1) == Some("marker").

@test
pub keep_number(): Bool -> keep(4, -1) == Some(4).

@test
pub stop(): Bool -> keep(4, 130) == None.
"#,
    );
    execute(source);
}

fn probe_project() -> (tempfile::TempDir, impl Fn(&str, &str) -> PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("src/probe");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        dir.path().join("terlan.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.0.1\"\n[build]\nsource_roots = [\"src\"]\n",
    )
    .unwrap();
    let write = move |name: &str, body: &str| {
        let path = source.join(format!("{name}.terl"));
        let module = format!("module probe.{name}.\n{body}\n");
        let formatted = crate::terlan_syntax::format_validated_source_module(&module).unwrap();
        fs::write(&path, formatted).unwrap();
        path
    };
    (dir, write)
}

#[test]
fn public_denial_follows_a_function_even_without_a_trait_import() {
    let (dir, write) = probe_project();
    for provider in ["First", "Second"] {
        write(
            provider,
            r#"
pub trait Transfer[T] { (value: T) measure(): Int. }.
pub impl Transfer for T { (value: T) measure(): Int -> 42. }.
pub call[T: Transfer](value: T): Int -> value.measure().
"#,
        );
    }
    write(
        "Local",
        r#"
import probe.First.{Transfer}.
pub struct Denied { value: Int }.
pub impl not Transfer[Denied].
pub local(): Denied -> Denied {value: 42}.
"#,
    );
    // Keep the receiver and function names identical while alternating the
    // provider. Only the first provider has a negative implementation.
    for (provider, expected) in [("First", ExitCode::from(1)), ("Second", ExitCode::SUCCESS)] {
        let cases = [
            (
                format!("import probe.{provider}.{{call}}."),
                "call(local())".to_owned(),
            ),
            (
                format!("import probe.{provider}.{{call, Transfer as Link}}."),
                "call(local())".to_owned(),
            ),
            (
                format!("import probe.{provider}.{{call}}."),
                "apply(local(), call)".to_owned(),
            ),
            (
                format!("import probe.{provider}."),
                format!("apply(local(), {provider}.call)"),
            ),
        ];
        for (import, invocation) in cases {
            let path = write(
                "BoundaryTest",
                &format!(
                    r#"
{import}
import probe.Local.{{local}}.
apply[T](value: T, f: (T) -> Int): Int -> f(value).
@test
pub transfer(): Bool -> {invocation} == 42.
"#
                ),
            );
            let status = crate::commands::test::run(
                CliCommand {
                    verb: Some("test".into()),
                    args: vec![
                        path.display().to_string(),
                        "--target".into(),
                        "terlan-vm".into(),
                    ],
                },
                CliState {
                    out_dir: dir.path().join("out"),
                    cache_dir: Some(dir.path().join("cache")),
                    ..CliState::default()
                },
            );
            assert_eq!(status, expected, "{import} {invocation}");
        }
    }
}

#[test]
fn renamed_traits_select_their_own_provider_and_complete_instance() {
    let (_dir, write) = probe_project();
    write(
        "Definitions",
        r#"
pub struct Gauge { reading: Int }.
pub gauge(reading: Int): Gauge -> Gauge {reading: reading}.
"#,
    );
    for (provider, offset) in [("First", 10), ("Second", 20)] {
        write(
            provider,
            &format!(
                r#"
import probe.Definitions.{{Gauge}}.
pub trait Measure[Output, Input] {{ (value: Input) mode(): Int. }}.
pub impl Measure[Int] for Gauge {{
    (value: Gauge) mode(): Int -> value.reading + {offset}.
}}.
pub impl Measure[String] for Gauge {{
    (value: Gauge) mode(): Int -> value.reading + {offset} + 1.
}}.
"#
            ),
        );
    }
    write(
        "Forward",
        r#"
import probe.First.{Measure as AMode}.
import probe.Second.{Measure as BMode}.
pub forward_a[I, O](target: O, value: AMode[O, I]): Int -> value.mode().
pub forward_b[I: BMode[O], O](target: O, value: I): Int -> value.mode().
"#,
    );
    let test = write(
        "BoundaryTest",
        r#"
import probe.Definitions.{gauge}.
import probe.Forward.{forward_a, forward_b}.
@test
pub select_provider(): Bool ->
    let value = gauge(3);
    forward_a(7, value) == 13 and forward_a("a", value) == 14
        and forward_b(7, value) == 23 and forward_b("a", value) == 24.
"#,
    );
    crate::commands::test::language_feature_full_coverage_test::check_type_suite(&test);
}

#[test]
fn imported_method_bounds_compare_providers_across_parameter_syntax() {
    let (dir, write) = probe_project();
    for provider in ["First", "Second"] {
        write(
            provider,
            "pub trait Filter[F] { (value: F) apply(): Int. }.",
        );
    }
    write(
        "Routes",
        r#"
import probe.First.{Filter}.
pub trait Routes[Owner] {
    (owner: Owner) attach(filter: Filter): Owner.
}.
"#,
    );
    for provider in ["First", "Second"] {
        for (binding, local, parameter) in [
            ("Filter", "Filter", "attach(filter: Filter)"),
            ("Filter as Hook", "Hook", "attach(filter: Hook)"),
            ("Filter as Hook", "Hook", "attach[Item: Hook](filter: Item)"),
        ] {
            // The negative program leaves the method unused so an unrelated
            // call-site error cannot stand in for declaration checking.
            let consumer = if provider == "First" {
                format!(
                    r#"
pub struct User {{ value: Int }}.
pub impl {local} for User {{ (value: User) apply(): Int -> value.value. }}.
@test
pub execute(): Bool -> (App {{applied: 0}}).attach(User {{value: 42}}).applied == 42.
"#
                )
            } else {
                "@test\npub execute(): Bool -> true.".to_owned()
            };
            let path = write(
                "FilterTest",
                &format!(
                    r#"
import probe.{provider}.{{{binding}}}.
import probe.Routes.{{Routes}}.
pub struct App {{ applied: Int }}.
pub impl Routes for App {{
    (owner: App) {parameter}: App -> App {{applied: filter.apply()}}.
}}.
{consumer}
"#
                ),
            );
            let status = crate::commands::test::run(
                CliCommand {
                    verb: Some("test".into()),
                    args: vec![
                        path.display().to_string(),
                        "--target".into(),
                        "terlan-vm".into(),
                    ],
                },
                CliState {
                    out_dir: dir.path().join("out"),
                    cache_dir: Some(dir.path().join("cache")),
                    ..CliState::default()
                },
            );
            let expected = if provider == "First" {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            };
            assert_eq!(status, expected, "{provider} {parameter}");
        }
    }
}
