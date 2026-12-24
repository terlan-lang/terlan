//! Exercise standard VM actors through their typed command and reply protocols.
use super::{caller_type, run_domain_range, run_domains, DOMAINS};

fn service(name: &str, imports: &str, checks: &str) {
    // Keep service and mailbox helpers inside the same specialization
    // budget as user programs. Each domain runs with both branch orders.
    for start in (0..DOMAINS.len()).step_by(10) {
        let domains = start..(start + 10).min(DOMAINS.len());
        let mut source = format!(
            r#"import std.vm.{{Process, Bytes, BitString, {name}}}.
import std.vm.Process.{{Entry, Process}}.
import std.vm.{name}.{{{imports}}}.
import std.core.Option.{{Option, Some, None}}.
import std.core.Result.{{Result, Ok, Err}}.
"#
        );
        for i in domains.clone() {
            let ty = caller_type(i);
            let tag = 970 + i;
            source.push_str(&format!(
                "pub spawn_{tag}(): Unit -> {name}.serve[{ty}](Domains.left{i}()).\n"
            ));
        }
        run_domain_range(domains, &[], &source, |i| {
            let ty = caller_type(i);
            let tag = 970 + i;
            let checks = checks.replace("$T", ty).replace("$i", &i.to_string());
            format!(
                r#"let process = Process.entry[{name}Command[{ty}]]({tag}).spawn();
    let chosen = if {{flag -> a; _ -> b}};
    {checks}"#
            )
        });
    }
}

#[test]
fn task_results_survive_monitoring_and_cancellation() {
    service(
        "Task",
        "Task, TaskCommand",
        r#"let task = Task(process, chosen);
    let _watch = task.monitor();
    let result = task.result(1);
    let _stop = task.cancel();
    let _parked = Process.yield_now();
    Domains.scalar$i(result) and result == a"#,
    );
}

#[test]
fn agent_updates_return_the_previous_state() {
    service(
        "Agent",
        "Agent, AgentCommand",
        r#"let agent = Agent.start[$T](process, chosen);
    let prior = agent.get_and_update(1, b);
    let current = agent.get(2);
    let _stop = agent.stop(3);
    Domains.scalar$i(prior) and prior == chosen and Domains.scalar$i(current) and current == b"#,
    );
}

#[test]
fn server_calls_and_casts_retain_ordered_state() {
    service(
        "GenServer",
        "ServerRef, GenServerCommand",
        r#"let server = ServerRef(process, chosen);
    let first = server.call(1, b);
    let _cast = server.cast(chosen);
    let second = server.call(2, a);
    let last = server.stop(3);
    Domains.scalar$i(first) and first == a and Domains.scalar$i(second)
        and second == chosen and Domains.scalar$i(last) and last == a"#,
    );
}

#[test]
fn tagged_reply_payloads_survive_suspension() {
    run_domains(
        r#"import std.vm.Process.
type Answer[T] = {Atom["answer"], request: Int, item: T}.
read[T](value: Answer[T]): T ->
    let _yielded = Process.yield_now();
    case value { Answer(_request, item) -> item }.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let observed = read(Answer(7, chosen));
    Domains.scalar{i}(observed) and observed == chosen"#
            )
        },
    );
}

#[test]
fn queued_replies_keep_unrelated_requests_in_order() {
    run_domains(
        r#"import std.vm.{Message, Process, Task, Bytes, BitString}.
import std.vm.Task.{TaskReply}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let first = if {{flag -> a; _ -> b}};
    let second = if {{flag -> b; _ -> a}};
    let owner = Process.current[TaskReply[{ty}]]();
    let _one = owner.send(Message.wrap[TaskReply[{ty}]](TaskReply(1, first)));
    let _two = owner.send(Message.wrap[TaskReply[{ty}]](TaskReply(2, second)));
    let selected = Task.await_reply[{ty}](2, first);
    let _parked = Process.yield_now();
    let pending = Task.await_reply[{ty}](1, second);
    Domains.scalar{i}(selected) and selected == second
        and Domains.scalar{i}(pending) and pending == first"#
            )
        },
    );
}

#[test]
fn process_addresses_preserve_nested_collection_protocols() {
    run_domains(
        r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let values = if {{flag -> [a, b]; _ -> [b, a]}};
    let owner = Process.current[{{Bool, List[{ty}]}}]();
    let _sent = owner.send(Message.wrap[{{Bool, List[{ty}]}}]({{flag, values}}));
    let message = Process.receive[{{Bool, List[{ty}]}}]().unwrap();
    let _parked = Process.yield_now();
    case message {{
        {{choice, items}} -> choice == flag and Domains.items{i}(items) and items == values
    }}"#
            )
        },
    );
}

// Keep each child alive after the reply so its owner can inspect and
// remove relationships before requesting termination.
fn add_echo_children(source: &mut String) {
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        let tag = 1010 + i;
        source.push_str(&format!(
            r#"pub spawn_{tag}(): Unit ->
    let {{address, value}} = Process.receive[{{Process[{ty}], {ty}}}]().unwrap();
    let _sent = address.send(Message.wrap[{ty}](value));
    let _hold = Process.receive[Unit]();
    Unit.
"#
        ));
    }
}

#[test]
fn supervised_handles_preserve_live_protocols_and_monitor_ownership() {
    let mut source = String::from(
        r#"import std.vm.{Message, Process, Supervisor, Bytes, BitString}.
import std.vm.Process.{Entry, Process}.
import std.vm.Supervisor.{ChildSpec, OneForOne, Supervisor, Temporary}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
    );
    add_echo_children(&mut source);
    run_domains(&source, |i| {
        let ty = caller_type(i);
        let tag = 1010 + i;
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let id = if {{flag -> {tag}; _ -> {tag} + 100}};
    let root = Supervisor(id, OneForOne, 2, 100);
    let entry = Process.entry[{{Process[{ty}], {ty}}}]({tag});
    let spec = ChildSpec(1, entry, Temporary, 0, 0, 0, 0);
    when {{
        Ok(child) <- root.start_child(spec);
        Ok(current) <- root.current_child(spec)
    }} else {{ _ -> false }};
    let watch = current.monitor();
    let owner = Process.current[{ty}]();
    let _sent = child.send(Message.wrap[{{Process[{ty}], {ty}}}]({{owner, chosen}}));
    let result = Process.receive[{ty}]().unwrap();
    let removed = watch.demonitor();
    case root.stop_child(spec) {{
        Ok(_) -> child == current and removed and Domains.scalar{i}(result) and result == chosen;
        Err(_) -> false
    }}"#
        )
    });
}

#[test]
fn user_types_named_like_vm_handles_keep_their_payload_layouts() {
    run_domains(
        r#"import std.vm.Process.
struct Entry[T] { value: T }.
struct Message[T] { value: T }.
struct Monitor[T] { value: T }.
park[T](entry: Entry[List[T]], message: Message[T]): Monitor[{List[T], T}] ->
    let _yielded = Process.yield_now();
    Monitor {value: {entry.value, message.value}}.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let observed = park(Entry {{value: [a, b]}}, Message {{value: chosen}});
    let {{items, item}} = observed.value;
    Domains.items{i}(items) and items == [a, b] and Domains.scalar{i}(item) and item == chosen"#
            )
        },
    );
}

#[test]
fn resource_ownership_and_live_values_survive_acquire_and_release() {
    run_domains(
        r#"import std.vm.{Process, Bytes, BitString}.
import std.vm.Process.{Resource, ResourceKind}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
acquire[K](kind: ResourceKind[K]): Resource[K] -> kind.acquire().
retain[T](kind: ResourceKind[{Bool, List[T]}], value: T): {Bool, T} ->
    let resource = acquire(kind);
    let _parked = Process.yield_now();
    let released = resource.release();
    {released, value}.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let kind = Process.resource_kind[{{Bool, List[{ty}]}}](7);
    let {{released, value}} = retain(kind, chosen);
    released and Domains.scalar{i}(value) and value == chosen"#
            )
        },
    );
}

#[test]
fn detached_children_keep_protocols_across_links_and_cancellation() {
    let mut source = String::from(
        r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.vm.Process.{Entry, Process}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
launch[T](entry: Entry[T]): Process[T] -> entry.spawn_detached().
"#,
    );
    add_echo_children(&mut source);
    run_domains(&source, |i| {
        let ty = caller_type(i);
        let tag = 1010 + i;
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let entry = Process.entry[{{Process[{ty}], {ty}}}]({tag});
    let child = launch(entry);
    let _linked = child.link();
    let owner = Process.current[{ty}]();
    let _sent = child.send(Message.wrap[{{Process[{ty}], {ty}}}]({{owner, chosen}}));
    let result = Process.receive[{ty}]().unwrap();
    let removed = child.unlink();
    let _cancel = child.cancel();
    let _parked = Process.yield_now();
    removed and Domains.scalar{i}(result) and result == chosen"#
        )
    });
}

#[test]
fn live_payloads_survive_timer_and_scheduler_transitions() {
    run_domains(
        r#"import std.vm.Process.
import std.vm.Process.Timer.
wait(timer: Timer): Unit -> timer.sleep().
resume[T](value: T): T ->
    let _lower = Process.background().schedule();
    let _slept = wait(Process.timer(3));
    let _raise = Process.priority().schedule();
    let _yielded = Process.yield_now();
    let _normal = Process.normal().schedule();
    value.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let observed = resume(chosen);
    Domains.scalar{i}(observed) and observed == chosen"#
            )
        },
    );
}

fn supervised_references(checks: &str) {
    let mut source = String::from(
        r#"import std.vm.{Message, Process, Supervisor, Bytes, BitString}.
import std.vm.Process.{Entry, Process}.
import std.vm.Supervisor.{ChildSpec, OneForOne, Supervisor, Permanent, Temporary}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
    );
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        let tag = 1110 + i;
        source.push_str(&format!(
            r#"pub spawn_{tag}(): Unit ->
    let {{address, value}} = Process.receive[{{Process[{ty}], {ty}}}]().unwrap();
    address.send(Message.wrap[{ty}](value)).
"#
        ));
    }
    run_domains(&source, |i| {
        let ty = caller_type(i);
        let tag = 1110 + i;
        let checks = checks
            .replace("$T", ty)
            .replace("$i", &i.to_string())
            .replace("$tag", &tag.to_string());
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let id = if {{flag -> {tag}; _ -> {tag} + 100}};
    let root = Supervisor(id, OneForOne, 3, 100);
    let entry = Process.entry[{{Process[{ty}], {ty}}}]({tag});
    let spec = ChildSpec(1, entry, Permanent, 0, 0, 0, 0);
    when {{ Ok(child) <- root.start_child(spec) }} else {{ _ -> false }};
    {checks}"#
        )
    });
}

#[test]
fn supervised_references_follow_replacements_with_the_original_protocol() {
    supervised_references(
        r#"let owner = Process.current[$T]();
    let watch = child.monitor();
    let _sent = child.send(Message.wrap[{Process[$T], $T}]({owner, chosen}));
    let first = Process.receive[$T]().unwrap();
    let _yielded = Process.yield_now();
    let old_active = watch.demonitor();
    when { Ok(next) <- root.current_child(spec) } else { _ -> false };
    let other = if {flag -> b; _ -> a};
    let _again = next.send(Message.wrap[{Process[$T], $T}]({owner, other}));
    let second = Process.receive[$T]().unwrap();
    when { Ok(_) <- root.stop_child(spec) } else { _ -> false };
    child != next and not old_active and Domains.scalar$i(first) and first == chosen
        and Domains.scalar$i(second) and second == other"#,
    );
}

#[test]
fn supervised_references_reject_a_different_mailbox_type() {
    supervised_references(
        r#"let wrong = Process.entry[{Process[$T], {Bool, $T}}]($tag);
    let other = ChildSpec(1, wrong, Permanent, 0, 0, 0, 0);
    let denied = case root.current_child(other) { Err(_) -> true; _ -> false };
    let protected = case root.stop_child(other) { Err(_) -> true; _ -> false };
    let alive = case root.current_child(spec) { Ok(current) -> current == child; _ -> false };
    let stopped = case root.stop_child(spec) { Ok(_) -> true; _ -> false };
    denied and protected and alive and stopped"#,
    );
}

#[test]
fn supervised_references_reject_a_different_restart_policy() {
    supervised_references(
        r#"let other = ChildSpec(1, entry, Temporary, 0, 0, 0, 0);
    let denied = case root.current_child(other) { Err(_) -> true; _ -> false };
    let protected = case root.stop_child(other) { Err(_) -> true; _ -> false };
    let alive = case root.current_child(spec) { Ok(current) -> current == child; _ -> false };
    let stopped = case root.stop_child(spec) { Ok(_) -> true; _ -> false };
    denied and protected and alive and stopped"#,
    );
}
