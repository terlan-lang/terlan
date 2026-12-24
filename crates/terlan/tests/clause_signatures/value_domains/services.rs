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

#[test]
fn supervised_references_preserve_nominally_distinct_protocols_with_equal_layouts() {
    let row = DOMAINS.iter().position(|d| d.0 == "Row").unwrap();
    let mut source = String::from(
        r#"import std.vm.{Message, Process, Supervisor, Bytes, BitString}.
import std.vm.Process.{Entry, Process}.
import std.vm.Supervisor.{ChildSpec, OneForOne, Supervisor, Temporary}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
    );
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        let tag = 1210 + i;
        source.push_str(&format!(
            r#"pub spawn_{tag}(): Unit ->
    let {{address, _, value}} = Process.receive[{{Process[{ty}], Domains.Row, {ty}}}]().unwrap();
    let _sent = address.send(Message.wrap[{ty}](value));
    let _hold = Process.receive[Unit]();
    Unit.
"#
        ));
    }
    run_domains(&source, |i| {
        let ty = caller_type(i);
        let tag = 1210 + i;
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let id = if {{flag -> {tag}; _ -> {tag} + 100}};
    let root = Supervisor(id, OneForOne, 2, 100);
    let entry = Process.entry[{{Process[{ty}], Domains.Row, {ty}}}]({tag});
    let wrong = Process.entry[{{Process[{ty}], Domains.Other, {ty}}}]({tag});
    let spec = ChildSpec(1, entry, Temporary, 0, 0, 0, 0);
    let other = ChildSpec(1, wrong, Temporary, 0, 0, 0, 0);
    when {{
        Ok(child) <- root.start_child(spec);
        Err(_) <- root.current_child(other);
        Err(_) <- root.stop_child(other);
        Ok(current) <- root.current_child(spec)
    }} else {{ _ -> false }};
    let message = {{Process.current[{ty}](), Domains.left{row}(), chosen}};
    let _sent = current.send(Message.wrap[{{Process[{ty}], Domains.Row, {ty}}}](message));
    let answer = Process.receive[{ty}]().unwrap();
    when {{ Ok(_) <- root.stop_child(spec) }} else {{ _ -> false }};
    current == child and Domains.scalar{i}(answer) and answer == chosen"#
        )
    });
}

#[test]
fn persistent_replacements_replay_the_selected_value_on_the_original_mailbox() {
    // The durable payload records which provider value to reconstruct.
    // Send the opposite branch after restart to distinguish replay from echo.
    for start in (0..DOMAINS.len()).step_by(10) {
        let domains = start..(start + 10).min(DOMAINS.len());
        let mut source = String::from(
            r#"import std.vm.{Message, Process, Supervisor, Bytes, BitString}.
import std.vm.Process.{Entry, Process}.
import std.vm.Supervisor.{ChildSpec, OneForOne, Supervisor, Permanent, Recovery}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
        );
        for i in domains.clone() {
            let ty = caller_type(i);
            let initial = 1310 + i;
            let restore = 1410 + i;
            source.push_str(&format!(
                r#"pub spawn_{initial}(): Unit ->
    let {{address, flag, chosen}} = Process.receive[{{Process[{{Bool, {ty}}}], Bool, {ty}}}]().unwrap();
    let marker = if {{flag -> 1; _ -> 2}};
    let stored = case Supervisor.checkpoint(1, Bytes.from_list([marker])) {{ Ok(_) -> true; _ -> false }};
    let appended = case Supervisor.append_event(2, Bytes.from_list([3])) {{ Ok(_) -> true; _ -> false }};
    let _sent = address.send(Message.wrap[{{Bool, {ty}}}]({{stored and appended, chosen}}));
    Process.exit_reason(7).fail().
pub spawn_{restore}(): Unit ->
    let {{address, opposite, fallback}} = Process.receive[{{Process[{{Bool, {ty}}}], Bool, {ty}}}]().unwrap();
    let answer = case Supervisor.restore() {{
        Ok(state) ->
            when {{
                [marker] <- state.state.to_list();
                [event] <- state.events;
                [delta] <- event.payload.to_list()
            }} else {{ _ -> {{false, fallback}} }};
            let replayed = if {{marker == 1 -> Domains.left{i}(); _ -> Domains.right{i}()}};
            let valid = state.generation == 1 and state.sequence == 1 and event.sequence == 2
                and delta == 3 and marker == (if {{opposite -> 2; _ -> 1}});
            {{valid, replayed}};
        Err(_) -> {{false, fallback}}
    }};
    let _sent = address.send(Message.wrap[{{Bool, {ty}}}](answer));
    let _hold = Process.receive[Unit]();
    Unit.
"#
            ));
        }
        run_domain_range(domains, &[], &source, |i| {
            let ty = caller_type(i);
            let initial = 1310 + i;
            let restore = 1410 + i;
            let protocol = format!("{{Process[{{Bool, {ty}}}], Bool, {ty}}}");
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let opposite = if {{flag -> b; _ -> a}};
    let id = if {{flag -> {initial}; _ -> {initial} + 100}};
    let path = if {{flag -> "left{i}.log"; _ -> "right{i}.log"}};
    let root = Supervisor(id, OneForOne, 3, 100);
    let spec = ChildSpec(1, Process.entry[{protocol}]({initial}), Permanent, 0, 0, 0, 0);
    let recovery = Recovery(path, "Branch", 1, Process.entry[{protocol}]({restore}));
    when {{ Ok(child) <- root.start_persistent_child(spec, recovery) }} else {{ _ -> false }};
    let owner = Process.current[{{Bool, {ty}}}]();
    let _sent = child.send(Message.wrap[{protocol}]({{owner, flag, chosen}}));
    let {{stored, first}} = Process.receive[{{Bool, {ty}}}]().unwrap();
    let _yielded = Process.yield_now();
    when {{ Ok(next) <- root.current_child(spec) }} else {{ _ -> false }};
    let _again = next.send(Message.wrap[{protocol}]({{owner, not flag, opposite}}));
    let {{valid, second}} = Process.receive[{{Bool, {ty}}}]().unwrap();
    when {{ Ok(_) <- root.stop_child(spec) }} else {{ _ -> false }};
    stored and valid and child != next and Domains.scalar{i}(first) and first == chosen
        and Domains.scalar{i}(second) and second == chosen"#
            )
        });
    }
}

#[test]
fn tuple_replies_join_received_and_local_values_in_both_orders() {
    run_domains(
        r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let me = Process.current[{ty}]();
    let _sent = me.send(Message.wrap[{ty}](a));
    let incoming = Process.receive[{ty}]().unwrap();
    let one = if {{flag -> {{true, incoming}}; _ -> {{false, b}}}};
    let two = if {{flag -> {{false, b}}; _ -> {{true, incoming}}}};
    let _pause = Process.yield_now();
    let {{first_flag, first}} = one;
    let {{second_flag, second}} = two;
    first_flag == flag and second_flag != flag and Domains.scalar{i}(first) and Domains.scalar{i}(second)
        and first == (if {{flag -> a; _ -> b}}) and second == (if {{flag -> b; _ -> a}})"#
            )
        },
    );
}

#[test]
fn mailbox_protocols_with_nested_reply_addresses_share_the_message_layout() {
    run_domains(
        r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.vm.Process.{Process}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
        |i| {
            let ty = caller_type(i);
            let request = format!("{{Process[{{Bool, {ty}}}], Bool, {ty}}}");
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let owner = Process.current[{{Bool, {ty}}}]();
    let address = Process.current[{request}]();
    let _sent = address.send(Message.wrap[{request}]({{owner, flag, chosen}}));
    let {{reply, mark, body}} = Process.receive[{request}]().unwrap();
    let _again = reply.send(Message.wrap[{{Bool, {ty}}}]({{mark, body}}));
    let {{observed, value}} = Process.receive[{{Bool, {ty}}}]().unwrap();
    observed == flag and Domains.scalar{i}(value) and value == chosen"#
            )
        },
    );
}

#[path = "services/siblings.rs"]
mod siblings;

fn bounded_service(handler: &str, check: &str) {
    service_with_policy("OneForOne", handler, check);
}

fn service_with_policy(policy: &str, handler: &str, check: &str) {
    for start in (0..DOMAINS.len()).step_by(10) {
        let domains = start..(start + 10).min(DOMAINS.len());
        let mut source = String::from(
            r#"import std.vm.{Message, Process, Supervisor, Bytes, BitString, GenServer}.
import std.vm.GenServer.{GenServerCall, GenServerCommand, GenServerReply, Supervised, ServiceUnavailable}.
import std.vm.Process.{Entry, Process, PeerDown, ReplyTimeout}.
import std.vm.Supervisor.{ChildSpec, OneForOne, OneForAll, RestForOne, Supervisor, Permanent, Temporary, Transient}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
        );
        for i in domains.clone() {
            let ty = caller_type(i);
            let tag = 1510 + i;
            let body = handler.replace("$T", ty).replace("$i", &i.to_string());
            source.push_str(&format!(
                r#"pub spawn_{tag}(): Unit ->
    let command = Process.receive[GenServerCommand[{ty}]]().unwrap();
    case command {{
        GenServerCommand(_, id, address, value) -> {body}
    }}.
"#
            ));
        }
        run_domain_range(domains, &[], &source, |i| {
            let ty = caller_type(i);
            let tag = 1510 + i;
            let body = check.replace("$T", ty).replace("$i", &i.to_string());
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let other = if {{flag -> b; _ -> a}};
    let name = if {{flag -> {tag}; _ -> {tag} + 100}};
    let root = Supervisor(name, {policy}, 4, 100);
    let entry = Process.entry[GenServerCommand[{ty}]]({tag});
    let spec = ChildSpec(1, entry, Permanent, 0, 0, 0, 0);
    when {{ Ok(child) <- root.start_child(spec) }} else {{ _ -> false }};
    let server = Supervised(root, spec);
    {body}"#
            )
        });
    }
}

#[test]
fn bounded_calls_follow_replacements_and_preserve_unmatched_replies() {
    bounded_service(
        r#"let _noise = GenServer.send_reply(address, 0, Domains.left$i());
            GenServer.send_reply(address, id, value)"#,
        r#"when {
        Err(ReplyTimeout) <- server.call_within(other, 0);
        Ok(one) <- server.call_within(chosen, 4);
        Ok(next) <- root.current_child(spec);
        Ok(two) <- server.call_within(other, 4);
        Ok(_) <- root.stop_child(spec);
        Err(ServiceUnavailable) <- server.call_within(chosen, 4)
    } else { _ -> false };
    let noise = Process.receive[GenServerReply[$T]]().unwrap();
    let another = Process.receive[GenServerReply[$T]]().unwrap();
    case {noise, another} {
        {GenServerReply(0, left), GenServerReply(0, right)} ->
            child != next and Domains.scalar$i(one) and Domains.scalar$i(two)
                and one == chosen and two == other and left == a and right == a;
        _ -> false
    }"#,
    );
}

#[test]
fn bounded_calls_report_exit_without_replaying_on_the_replacement() {
    bounded_service(
        "Process.exit_reason(7).fail()",
        r#"when {
        Err(PeerDown) <- server.call_within(chosen, 4);
        Ok(replacement) <- root.current_child(spec);
        Ok(snapshot) <- root.snapshot();
        [event] <- snapshot.restart_history;
        Ok(_) <- root.stop_child(spec)
    } else { _ -> false };
    child != replacement and event.restart_count == 1"#,
    );
}

#[test]
fn bounded_calls_time_out_without_accepting_a_stale_reply() {
    bounded_service(
        r#"let another = Process.receive[GenServerCommand[$T]]().unwrap();
            let _late = GenServer.send_reply(address, id, value);
            case another {
                GenServerCommand(_, next, owner, answer) -> GenServer.send_reply(owner, next, answer)
            }"#,
        r#"when {
        Err(ReplyTimeout) <- server.call_within(chosen, 2);
        Ok(answer) <- server.call_within(other, 4);
        Ok(_) <- root.stop_child(spec)
    } else { _ -> false };
    let late = Process.receive[GenServerReply[$T]]().unwrap();
    case late {
        GenServerReply(id, body) -> id > 0 and Domains.scalar$i(answer) and answer == other and body == chosen
    }"#,
    );
}

#[test]
fn shared_and_local_generic_arguments_join_in_both_orders() {
    run_domains(
        r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
choose[T](first: T, second: T, left: Bool): T -> if {left -> first; _ -> second}.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let me = Process.current[{ty}]();
    let _sent = me.send(Message.wrap[{ty}](a));
    let incoming = Process.receive[{ty}]().unwrap();
    let one = choose(incoming, b, flag);
    let two = choose(b, incoming, not flag);
    let _pause = Process.yield_now();
    Domains.scalar{i}(one) and Domains.scalar{i}(two)
        and one == two and one == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn monitored_replies_require_both_sender_and_request_identity() {
    bounded_service(
        "GenServer.send_reply(address, id, value)",
        r#"let watch = child.monitor();
    let id = watch.request_id();
    let address = Process.current[GenServerReply[$T]]();
    let _decoy = GenServer.send_reply(address, id, other);
    let command = GenServerCommand(GenServerCall, id, address, chosen);
    let _sent = child.send(Message.wrap[GenServerCommand[$T]](command));
    let result = watch.receive_reply[GenServerReply[$T]](
        4, (reply: GenServerReply[$T]) -> case reply { GenServerReply(key, _) -> key == id }
    );
    when {
        Ok(message) <- result;
        GenServerReply(key, answer) <- message.unwrap();
        Ok(_) <- root.stop_child(spec)
    } else { _ -> false };
    let leftover = Process.receive[GenServerReply[$T]]().unwrap();
    case leftover {
        GenServerReply(decoy_id, body) ->
            decoy_id == id and key == id and Domains.scalar$i(answer) and answer == chosen and body == other
    }"#,
    );
}

// Exercise real process entries. Each worker computes its result before
// receiving the owner's one-shot claim. No result-shaped witness is supplied.
fn running_tasks(handler: &str, check: &str) {
    for start in (0..DOMAINS.len()).step_by(5) {
        let domains = start..(start + 5).min(DOMAINS.len());
        let mut source = String::from(
            r#"import std.vm.{Message, Process, Supervisor, Bytes, BitString, Task, Timeout}.
import std.vm.Task.{Claim, TaskReply, Running}.
import std.vm.Process.{Entry, Process, PeerDown, ReplyTimeout}.
import std.vm.Supervisor.{ChildSpec, OneForOne, Supervisor, Temporary}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
        );
        for i in domains.clone() {
            let tag = 1640 + i;
            let body = handler
                .replace("$T", caller_type(i))
                .replace("$i", &i.to_string());
            source.push_str(&format!("pub spawn_{tag}(): Unit -> {body}.\n"));
        }
        run_domain_range(domains, &[], &source, |i| {
            let ty = caller_type(i);
            let tag = 1640 + i;
            let body = check.replace("$T", ty).replace("$i", &i.to_string());
            format!(
                r#"let name = if {{flag -> {tag}; _ -> {tag} + 100}};
    let root = Supervisor(name, OneForOne, 4, 100);
    let entry = Process.entry[Claim[{ty}]]({tag});
    let spec = ChildSpec(1, entry, Temporary, 0, 0, 0, 0);
    when {{ Ok(task) <- Task.start(root, 1, entry) }} else {{ _ -> false }};
    {body}"#
            )
        });
    }
}

#[test]
fn running_tasks_return_values_and_preserve_unrelated_replies() {
    running_tasks(
        "Task.complete[$T](Domains.left$i())",
        r#"let address = Process.current[TaskReply[$T]]();
    let _sent = address.send(Message.wrap[TaskReply[$T]](TaskReply(0, b)));
    when {
        Some(limit) <- Timeout.milliseconds(5000);
        Ok(value) <- task.result_within(limit);
        Err(_) <- root.current_child(spec)
    } else { _ -> false };
    let other = Process.receive[TaskReply[$T]]().unwrap();
    case other {
        TaskReply(key, saved) -> key == 0 and saved == b and value == a and Domains.scalar$i(value)
    }"#,
    );
}

#[test]
fn fallible_receive_preserves_a_payload_supplied_only_by_the_mailbox() {
    run_domains(
        r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
read[T](ready: Bool): Result[T, Bool] ->
    if { ready -> Ok(Process.receive[T]().unwrap()); _ -> Err(false) }.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let address = Process.current[{ty}]();
    let _sent = address.send(Message.wrap[{ty}](chosen));
    when {{
        Err(false) <- read[{ty}](false);
        Ok(value) <- read[{ty}](true)
    }} else {{ _ -> false }};
    Domains.scalar{i}(value) and value == chosen"#
            )
        },
    );
}

#[test]
fn optional_receive_preserves_a_payload_supplied_only_by_the_mailbox() {
    run_domains(
        r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
read[T](ready: Bool): Option[T] ->
    if { ready -> Some(Process.receive[T]().unwrap()); _ -> None }.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let address = Process.current[{ty}]();
    let _sent = address.send(Message.wrap[{ty}](chosen));
    when {{
        None <- read[{ty}](false);
        Some(value) <- read[{ty}](true)
    }} else {{ _ -> false }};
    Domains.scalar{i}(value) and value == chosen"#
            )
        },
    );
}

#[test]
fn optional_receive_preserves_aliased_payloads_with_and_without_locals() {
    run_domains(
        r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
pub type Received[T] = Option[T].
read[T](ready: Bool): Received[T] ->
    if { ready -> Some(Process.receive[T]().unwrap()); _ -> None }.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let address = Process.current[{ty}]();
    let _sent = address.send(Message.wrap[{ty}](chosen));
    let missing = read[{ty}](false);
    let next = read[{ty}](true);
    let _again = address.send(Message.wrap[{ty}](chosen));
    when {{
        None <- missing;
        Some(held) <- next;
        None <- read[{ty}](false);
        Some(value) <- read[{ty}](true)
    }} else {{ _ -> false }};
    Domains.scalar{i}(held) and Domains.scalar{i}(value) and held == chosen and value == held"#
            )
        },
    );
}

#[test]
fn running_tasks_distinguish_typed_failures_from_child_exits() {
    running_tasks(
        "Task.complete[$T](Domains.right$i())",
        r#"when {
        Some(limit) <- Timeout.milliseconds(5000);
        Ok(value) <- task.result_within(limit);
        Err(_) <- root.current_child(spec)
    } else { _ -> false };
    Domains.scalar$i(value) and value == b"#,
    );
}

#[test]
fn running_tasks_report_child_exit_without_restarting() {
    running_tasks(
        "Process.exit_reason(42).fail()",
        r#"when {
        Some(limit) <- Timeout.milliseconds(5000);
        Err(PeerDown) <- task.result_within(limit);
        Err(_) <- root.current_child(spec)
    } else { _ -> false };
    true"#,
    );
}

#[test]
fn running_tasks_cancel_parked_work_and_expire_deadlines() {
    running_tasks(
        "let _blocked = Process.receive[Unit](); Task.complete[$T](Domains.left$i())",
        r#"when {
        Some(limit) <- Timeout.milliseconds(2)
    } else { _ -> false };
    if {
        flag -> when {
            Ok(_) <- task.cancel();
            Err(PeerDown) <- task.result_within(limit);
            Err(_) <- root.current_child(spec)
        } else { _ -> false };
        true;
        _ -> when {
            Err(ReplyTimeout) <- task.result_within(limit);
            Err(_) <- root.current_child(spec)
        } else { _ -> false };
        true
    }"#,
    );
}

#[test]
fn running_tasks_end_when_their_parent_exits() {
    for start in (0..DOMAINS.len()).step_by(5) {
        let cases = start..(start + 5).min(DOMAINS.len());
        let mut source = String::from(
            r#"import std.vm.{Message, Process, Supervisor, Bytes, BitString, Task}.
import std.vm.Task.{Claim}.
import std.vm.Process.{Entry, Process, PeerDown}.
import std.vm.Supervisor.{ChildSpec, OneForOne, Supervisor, Temporary}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
        );
        for i in cases.clone() {
            let ty = caller_type(i);
            let worker = 1690 + i;
            let owner = 1740 + i;
            source.push_str(&format!(
                r#"pub spawn_{worker}(): Unit -> Task.complete[{ty}](Domains.left{i}()).
pub spawn_{owner}(): Unit ->
    let report = Process.receive[Process[Process[Claim[{ty}]]]]().unwrap();
    let root = Supervisor(1, OneForOne, 4, 100);
    let entry = Process.entry[Claim[{ty}]]({worker});
    let spec = ChildSpec(1, entry, Temporary, 0, 0, 0, 0);
    when {{
        Ok(_) <- Task.start(root, 1, entry);
        Ok(child) <- root.current_child(spec)
    }} else {{ _ -> Process.exit_reason(12).fail() }};
    let _sent = report.send(Message.wrap[Process[Claim[{ty}]]](child));
    let _finish = Process.receive[Process[Process[Claim[{ty}]]]]();
    Unit.
"#
            ));
        }
        run_domain_range(cases, &[], &source, |i| {
            let ty = caller_type(i);
            let owner = 1740 + i;
            format!(
                r#"let report = Process.current[Process[Claim[{ty}]]]();
    let parent = Process.entry[Process[Process[Claim[{ty}]]]]({owner}).spawn();
    let _sent = parent.send(Message.wrap[Process[Process[Claim[{ty}]]]](report));
    let child = Process.receive[Process[Claim[{ty}]]]().unwrap();
    let watch = child.monitor();
    let _stop = if {{flag -> parent.send(Message.wrap[Process[Process[Claim[{ty}]]]](report)); _ -> parent.cancel()}};
    case watch.receive_reply[Unit](6, (_value: Unit) -> true) {{
        Err(PeerDown) -> true;
        _ -> false
    }}"#
            )
        });
    }
}

// A second claim is the barrier. The worker cannot publish the expired
// reply before its owner starts waiting for a fresh one from the same PID.
#[test]
fn running_tasks_skip_late_replies_from_an_expired_claim() {
    running_tasks(
        r#"let first = Process.receive[Claim[$T]]().unwrap();
    let next = Process.receive[Claim[$T]]().unwrap();
    case first {
        Claim(old, owner) ->
            let _late = owner.send(Message.wrap[TaskReply[$T]](TaskReply(old, Domains.right$i())));
            case next {
                Claim(key, address) ->
                    address.send(Message.wrap[TaskReply[$T]](TaskReply(key, Domains.left$i())))
            }
    }"#,
        r#"when {
        Ok(child) <- root.current_child(spec);
        Some(limit) <- Timeout.milliseconds(5000)
    } else { _ -> false };
    let watch = child.monitor();
    let old = watch.request_id();
    let owner = Process.current[TaskReply[$T]]();
    let _sent = child.send(Message.wrap[Claim[$T]](Claim(old, owner)));
    when {
        Err(ReplyTimeout) <- watch.receive_until[TaskReply[$T]](
            () -> true, (_reply: TaskReply[$T]) -> true
        );
        Ok(value) <- task.result_within(limit);
        Err(_) <- root.current_child(spec)
    } else { _ -> false };
    case Process.receive[TaskReply[$T]]().unwrap() {
        TaskReply(key, saved) ->
            key == old and saved == b and value == a and Domains.scalar$i(value)
    }"#,
    );
}
