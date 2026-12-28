use super::test_support::*;

#[test]
fn syntax_output_rejects_std_show_fallback_for_secret() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module denied_std_show_fallback.\n\
import std.core.Secret.{Secret}.\n\
import std.core.String.{Show}.\n\
pub render[T: Show](value: T): String -> value.to_string().\n\
pub leak(value: Secret): String -> render(value).\n",
        "std/core/Secret.terl",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic.message
            == "at `render` call site: expected trait bound `Show[std.core.Secret]`"),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
fn syntax_output_rejects_std_equal_for_secret_with_canonical_trait_name() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        include_str!("../../../../../tests/std/negative/core/SecretRejectsEqualTest.terl"),
        "std/core/Secret.terl",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic.message
            == "at `equal` call site: expected trait bound `Equal[std.core.Secret]`"),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
fn syntax_output_rejects_std_ordering_for_secret_with_canonical_trait_name() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        include_str!("../../../../../tests/std/negative/core/SecretRejectsOrderingTest.terl"),
        "std/core/Secret.terl",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic.message
            == "at `compare` call site: expected trait bound `Ordering[std.core.Secret]`"),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
fn syntax_output_accepts_std_show_for_int() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module allowed_std_show.\n\
import std.core.String.{Show}.\n\
pub render[T: Show](value: T): String -> value.to_string().\n\
pub expose(value: Int): String -> render(value).\n",
        "std/core/String.terl",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

#[test]
fn syntax_output_rejects_persistent_actor_state_without_persistence() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module denied_persistent_actor_state.\n\
import std.vm.PersistentActor.\n\
import std.vm.PersistentActor.{ActorId, Persistable, SchemaId, SnapshotPlan}.\n\
pub struct EphemeralState { value: Int }.\n\
pub snapshot(actor: ActorId, schema: SchemaId, state: EphemeralState): SnapshotPlan ->\n\
    PersistentActor.snapshot(actor, schema, 1, state).\n",
        "std/vm/PersistentActor.terl",
    );

    let expected = concat!(
        "at `std.vm.PersistentActor.snapshot` call site: expected trait bound ",
        "`Persistable[EphemeralState]`"
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message == expected),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies default persistence evidence keeps ordinary actor state usable.
#[test]
fn syntax_output_accepts_persistent_actor_state_with_persistence() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module allowed_persistent_actor_state.\n\
import std.vm.PersistentActor.\n\
import std.vm.PersistentActor.{ActorId, Persistable, SchemaId, SnapshotPlan}.\n\
pub snapshot(actor: ActorId, schema: SchemaId, state: String): SnapshotPlan ->\n\
    PersistentActor.snapshot(actor, schema, 1, state).\n",
        "std/vm/PersistentActor.terl",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

#[test]
fn syntax_output_rejects_actor_message_without_delivery() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module denied_actor_message.\n\
import std.vm.Message.\n\
import std.vm.Process.\n\
import std.vm.Process.{ActorMessage}.\n\
import std.vm.Process.{Process as ProcessHandle}.\n\
pub struct LocalOnlyMessage { value: Int }.\n\
pub deliver(process: ProcessHandle[LocalOnlyMessage], value: LocalOnlyMessage): Unit ->\n\
    Process.send[LocalOnlyMessage](process, Message.wrap[LocalOnlyMessage](value)).\n",
        "std/vm/Process.terl",
    );

    let expected = concat!(
        "at `std.vm.Process.send` call site: expected trait bound ",
        "`ActorMessage[LocalOnlyMessage]`"
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message == expected),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
fn syntax_output_rejects_cluster_payload_without_node_transfer() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module denied_cluster_payload.\n\
import std.vm.Cluster.\n\
import std.vm.Cluster.{SendAcrossNode, SendResult, Session}.\n\
pub struct LocalOnlyPayload { value: Int }.\n\
pub deliver(session: Session, payload: LocalOnlyPayload): SendResult ->\n\
    session.send(\"message\", payload).\n",
        "std/vm/Cluster.terl",
    );

    let expected = concat!(
        "at `send` call site: expected trait bound ",
        "`SendAcrossNode[LocalOnlyPayload]`"
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message == expected),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies default delivery evidence keeps ordinary actor and node values usable.
#[test]
fn syntax_output_accepts_actor_and_node_values_with_delivery() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module allowed_actor_and_node_values.\n\
import std.vm.Cluster.\n\
import std.vm.Cluster.{Frame, SendAcrossNode, SendResult, Session}.\n\
import std.vm.Message.\n\
import std.vm.Process.\n\
import std.vm.Process.{ActorMessage}.\n\
import std.vm.Process.{Process as ProcessHandle}.\n\
pub actor(process: ProcessHandle[String], value: String): Unit ->\n\
    Process.send[String](process, Message.wrap[String](value)).\n\
pub node(session: Session, value: String): SendResult ->\n\
    session.send(\"message\", value).\n",
        "std/vm/Process.terl",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Wrapping a handle cannot make it durable.
#[test]
fn snapshot_rejects_nested_actor_state() {
    for (declaration, ty, expected) in [
        ("", "Process[Int]", "Process"),
        ("", "Message[Int]", "Message"),
        ("", "Resource[Int]", "Resource"),
        (
            "struct Data { items: List[{Int, Process[Int]}] }.",
            "Data",
            "Process",
        ),
        ("struct Box[T] { item: T }.", "Box[Message[Int]]", "Message"),
    ] {
        let source = format!(
            r#"
module forbidden.
import std.vm.PersistentActor.{{ActorId, SchemaId, SnapshotPlan, Persistable, snapshot}}.
import std.vm.Process.{{Process, Resource}}.
import std.vm.Message.{{Message}}.
{declaration}
pub plan(actor: ActorId, schema: SchemaId, state: {ty}): SnapshotPlan ->
    actor.snapshot(schema, 1, state).
"#
        );
        let diagnostics =
            check_syntax_output_with_std_interfaces(&source, "std/vm/PersistentActor.terl");
        assert!(
            diagnostics.iter().any(
                |d| d.message.contains("non_persistable_state") && d.message.contains(expected)
            ),
            "{ty}: {diagnostics:?}"
        );
    }
}

/// Only a binding to the VM resource carries its restriction.
#[test]
fn snapshot_accepts_local_process_record() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        r#"
module ordinary.
import std.vm.PersistentActor.{ActorId, SchemaId, SnapshotPlan, Persistable, snapshot}.
pub struct Process[T] { value: T }.
pub plan(actor: ActorId, schema: SchemaId, state: Process[Int]): SnapshotPlan ->
    actor.snapshot(schema, 1, state).
"#,
        "std/vm/PersistentActor.terl",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// The caller cannot omit an actor-local field by importing a record alone.
#[test]
fn snapshot_checks_foreign_record_storage() {
    let contracts = [
        r#"module std.vm.PersistentActor.
pub trait Persistable[T] { (value: T) persist(): T. }.
pub impl Persistable for T { (value: T) persist(): T -> value. }.
pub save[T: Persistable](value: T): Int -> 1."#,
        "module std.vm.Process. pub opaque type Process[T].",
        "module account.Data. import std.vm.Process.{Process as Child}. pub struct Data { child: Child[Int] }.",
    ];
    let diagnostics=check_syntax_output_with_interfaces(
        "module account.Writer. import std.vm.PersistentActor.{Persistable, save}. import account.Data.{Data}. pub write(data: Data): Int -> save(data).",
        &contracts,
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("non_persistable_state") && d.message.contains("Process")),
        "{diagnostics:?}"
    );
}

/// Imported handles stay non-durable through renaming, records and containers.
#[test]
fn snapshot_checks_opaque_provider_identity() {
    let providers = [
        r#"module std.vm.PersistentActor.
pub trait Persistable[T] { (value: T) persist(): T. }.
pub impl Persistable for T { (value: T) persist(): T -> value. }.
pub save[T: Persistable](value: T): Int -> 1."#,
        r#"module data.Stream.
pub opaque type Cursor.
pub struct Packet[T] { data: T }.
pub struct Wrapper { packet: Packet[Cursor] }."#,
        "module std.vm.Bytes. pub opaque type Bytes.",
    ];
    let cases = [
        ("import data.Stream.{Cursor as Handle}.", "Handle", true),
        ("import data.Stream.{Wrapper}.", "List[Wrapper]", true),
        ("opaque type Cursor.", "Cursor", true),
        (
            "opaque type Cursor. opaque type Local = {Int, Cursor}.",
            "Local",
            true,
        ),
        ("struct Cursor { index: Int }.", "Cursor", false),
        ("opaque type Count = Int.", "Count", false),
        ("import std.vm.Bytes.{Bytes}.", "List[Bytes]", false),
        ("opaque type Bytes.", "Bytes", true),
    ];
    for (decl, ty, denied) in cases {
        let source = format!(
            "module app.Write. import std.vm.PersistentActor.{{Persistable, save}}. {decl}
             pub write(data: {ty}): Int -> save(data)."
        );
        let diagnostics = check_syntax_output_with_interfaces(&source, &providers);
        if denied {
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.message.contains("non_persistable_state")),
                "{decl} {ty}: {diagnostics:?}"
            );
        } else {
            assert!(diagnostics.is_empty(), "{decl} {ty}: {diagnostics:?}");
        }
    }
}
