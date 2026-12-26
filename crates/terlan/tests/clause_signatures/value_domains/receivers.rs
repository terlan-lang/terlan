//! Imported receiver selection must follow the checked declaration owner.
use super::{fs, run, run_domains, run_with_modules, write_provider, DOMAINS};

const OPERANDS: &str = r#"module provider.Operands.
pub struct Operand[T] { value: T }.
pub pack[T](value: T): Operand[T] -> Operand {value: value}.
pub (left: Operand[T]) combine(right: T): T -> left.value.
"#;

#[test]
fn captured_callback_and_method_dispatch_keep_separate_targets() {
    run_with_modules(
        &[("Operands", OPERANDS)],
        r#"import provider.Operands.{Operand, pack}.
wrap[T](combine: (Operand[T], T) -> T, other: T): (Operand[T]) -> T ->
    (value: Operand[T]) -> combine(value, other).
reverse[T](other: T, combine: (Operand[T], T) -> T): (Operand[T]) -> T ->
    (value: Operand[T]) -> combine(value, other).
last[T](left: Operand[T], right: T): T -> right.
"#,
        |i| {
            format!(
                r#"let input = if {{ flag -> a; _ -> b }};
    let other = if {{ flag -> b; _ -> a }};
    let apply = wrap(last, other);
    let reversed = reverse(other, last);
    let value = pack(input);
    let result = apply(value);
    let control = reversed(value);
    Domains.scalar{i}(result) and Domains.scalar{i}(control)
        and result == other and control == other and value.combine(other) == input"#
            )
        },
    );
}

#[test]
fn receiver_chains_keep_the_returned_provider() {
    run_with_modules(
        &[
            ("Operands", OPERANDS),
            (
                "Dispatch",
                r#"module provider.Dispatch.
pub struct Dispatch[S, T] { state: S, result: T }.
pub send[S, T](state: S, result: T): Dispatch[S, T] -> Dispatch {state: state, result: result}.
pub (dispatch: Dispatch[S, T]) output(): T -> dispatch.result.
pub trait Choose[Owner] { (value: Owner) choose(other: Owner): Owner -> other. }.
pub impl Choose for Dispatch[S, T] {}.
pub (value: Dispatch[S, T]) choose(_other: Dispatch[S, T]): Dispatch[S, T] -> value.
"#,
            ),
            (
                "Service",
                r#"import provider.Dispatch.{Dispatch, send}.
import provider.Operands.{Operand, pack}.
module provider.Service.
pub dispatch[T](value: T): Dispatch[Bool, Operand[T]] -> send(true, pack(value)).
"#,
            ),
        ],
        "import provider.Dispatch.{Choose}.\nimport provider.Service.{dispatch}.\n",
        |i| {
            format!(
                r#"let selected = if {{ flag -> a; _ -> b }};
    let other = if {{ flag -> b; _ -> a }};
    let answer = dispatch(selected).output().combine(b);
    let chosen = dispatch(selected).choose(dispatch(other)).output().combine(other);
    Domains.scalar{i}(answer) and answer == selected and chosen == selected"#
            )
        },
    );
}

#[test]
fn same_named_generic_receivers_dispatch_by_owner() {
    local_receiver_parameters("T", "T");
}

#[test]
fn same_named_generic_receivers_keep_distinct_parameter_names() {
    local_receiver_parameters("FirstItem", "SecondItem");
}

fn local_receiver_parameters(first: &str, second: &str) {
    fn provider(name: &str, parameter: &str, body: &str) -> String {
        format!(
            r#"module provider.{name}.
pub struct Envelope[{parameter}] {{ value: {parameter} }}.
pub pack[{parameter}](value: {parameter}): Envelope[{parameter}] -> Envelope {{value: value}}.
pub (item: Envelope[{parameter}]) pick(other: {parameter}): {parameter} -> {body}.
"#
        )
    }
    run_with_modules(
        &[
            ("First", &provider("First", first, "item.value")),
            ("Second", &provider("Second", second, "other")),
        ],
        "import provider.{First, Second}.\n",
        |i| {
            format!(
                r#"let input = if {{ flag -> a; _ -> b }};
    let other = if {{ flag -> b; _ -> a }};
    let first = First.pack(input).pick(other);
    let second = Second.pack(input).pick(other);
    Domains.scalar{i}(first) and Domains.scalar{i}(second)
        and first == input and second == other"#
            )
        },
    );
}

#[test]
fn nested_optional_receiver_results_keep_the_declared_payload() {
    run_with_modules(
        &[
            ("Operands", OPERANDS),
            (
                "Service",
                r#"import std.core.Option.{Option, Some, None}.
import provider.Operands.{Operand, pack}.
module provider.Service.
pub lookup[T](key: Bool, value: T): Option[Operand[T]] -> if { key -> Some(pack(value)); _ -> None }.
"#,
            ),
        ],
        "import std.core.Option.{Some, None}.\nimport provider.Service.{lookup}.\n",
        |i| {
            format!(
                r#"let selected = case lookup(flag, a) {{ Some(item) -> item.combine(b); None -> b }};
    Domains.scalar{i}(selected) and selected == (if {{ flag -> a; _ -> b }})"#
            )
        },
    );
}

#[test]
fn same_shaped_foreign_receivers_cannot_supply_callback_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    for name in ["First", "Second"] {
        fs::write(root.join(format!("src/provider/{name}.terl")), format!(
            "module provider.{name}.\npub struct Envelope[T] {{ value: T }}.\npub pack[T](value: T): Envelope[T] -> Envelope {{value: value}}.\n"
        )).unwrap();
    }
    let mut source = String::from(
        r#"import provider.{Domains, First, Second}.
relay[T](accept: (First.Envelope[T]) -> T, value: T): T -> accept(First.pack(value)).
foreign[T](value: Second.Envelope[T]): T -> value.value.
"#,
    );
    let mut checks = String::new();
    for i in 0..DOMAINS.len() {
        checks.push_str(&format!("assert(verify{i}());\n"));
        source.push_str(&format!(
            "verify{i}(): Bool -> Domains.scalar{i}(relay(foreign, Domains.left{i}())).\n"
        ));
    }
    let program = source + &checks + "Unit.\n";
    fs::write(root.join("Foreign.terls"), &program).unwrap();
    let error = run(root, &["check", "Foreign.terls"], false);
    assert!(!error.contains("native_ir."), "{error}");
    for part in [
        "error[type_mismatch]",
        "provider.First.Envelope",
        "provider.Second.Envelope",
    ] {
        assert_eq!(error.matches(part).count(), DOMAINS.len(), "{error}");
    }
    for i in 0..DOMAINS.len() {
        assert!(
            error.contains(&format!("Foreign.terls:{}:", i + 4)),
            "{error}"
        );
    }
    fs::write(
        root.join("Same.terls"),
        program.replace("Second.Envelope", "First.Envelope"),
    )
    .unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Same.terls"], true);
    }
}

#[test]
fn fluent_replacements_keep_the_receiver_domain_and_original_value() {
    run_with_modules(
        &[(
            "Builder",
            r#"module provider.Builder.
pub struct Builder[T] { value: T }.
pub start[T](item: T): Builder[T] -> Builder {value: item}.
pub (builder: Builder[T]) put(item: T): Builder[T] -> start(item).
pub (builder: Builder[T]) finish(): T -> builder.value.
"#,
        )],
        "import provider.Builder.{Builder, start}.\n",
        |i| {
            let chain = ".put(a).put(b)".repeat(10);
            format!(
                r#"let initial = start(a);
    let next = if {{ flag -> initial{chain}; _ -> initial.put(b).put(a) }};
    let result = next.finish();
    Domains.scalar{i}(result) and initial.finish() == a
        and result == (if {{ flag -> b; _ -> a }})"#
            )
        },
    );
}

#[test]
fn receiver_sends_retain_payload_domains_across_a_yield() {
    run_domains(
        r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
        |i| {
            let ty = super::caller_type(i);
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let owner = Process.current[{ty}]();
    let _sent = owner.send(Message.wrap[{ty}](selected));
    let _parked = Process.yield_now();
    let result = Process.receive[{ty}]().unwrap();
    let pair = Process.current[{{Bool, {ty}}}]();
    let _seed = pair.send(Message.wrap[{{Bool, {ty}}}]({{flag, selected}}));
    let {{stored, saved}} = Process.receive[{{Bool, {ty}}}]().unwrap();
    let first = if {{ flag -> {{flag, Domains.left{i}()}}; _ -> {{stored, saved}} }};
    let second = if {{ flag -> {{stored, saved}}; _ -> {{flag, Domains.right{i}()}} }};
    let _first = pair.send(Message.wrap[{{Bool, {ty}}}](first));
    let _second = pair.send(Message.wrap[{{Bool, {ty}}}](second));
    let {{tag1, one}} = Process.receive[{{Bool, {ty}}}]().unwrap();
    let {{tag2, two}} = Process.receive[{{Bool, {ty}}}]().unwrap();
    Domains.scalar{i}(result) and result == selected
        and flag == tag1 and flag == tag2 and one == selected and two == selected"#
            )
        },
    );
}

const MAILBOX: &str = r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.vm.Process.{ActorMessage}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
struct Letter[T] { item: T }.
struct Reply[T] { item: T }.
queue[T: ActorMessage](item: T): Unit ->
    let owner = Process.current[T]();
    owner.send(Message.wrap[T](item)).
"#;

#[test]
fn generic_mailbox_delivery_preserves_distinct_envelopes() {
    run_domains(MAILBOX, |i| {
        let ty = super::caller_type(i);
        format!(
            r#"let first = if {{flag -> a; _ -> b}};
    let second = if {{flag -> b; _ -> a}};
    let _letter = queue[Letter[{ty}]](Letter {{item: first}});
    let _reply = queue[Reply[{ty}]](Reply {{item: second}});
    let reply = Process.receive[Reply[{ty}]]().unwrap();
    let _parked = Process.yield_now();
    let letter = Process.receive[Letter[{ty}]]().unwrap();
    Domains.scalar{i}(letter.item) and Domains.scalar{i}(reply.item)
        and letter.item == first and reply.item == second"#
        )
    });
}

#[test]
fn nested_mailbox_envelopes_keep_record_payloads() {
    run_domains(MAILBOX, |i| {
        let ty = super::caller_type(i);
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    let _sent = queue[Reply[Letter[{ty}]]](Reply {{item: Letter {{item: selected}}}});
    let _parked = Process.yield_now();
    let reply = Process.receive[Reply[Letter[{ty}]]]().unwrap();
    Domains.scalar{i}(reply.item.item) and reply.item.item == selected"#
        )
    });
}

#[test]
fn selective_receives_preserve_skipped_payloads_after_suspension() {
    run_domains(MAILBOX, |i| {
        let ty = super::caller_type(i);
        format!(
            r#"let first = if {{flag -> a; _ -> b}};
    let wanted = if {{flag -> b; _ -> a}};
    let _skip = queue[{ty}](first);
    let _pick = queue[{ty}](wanted);
    let picked = Process.receive_where[{ty}]((item: {ty}) ->
        let _parked = Process.yield_now();
        item == wanted).unwrap();
    let remaining = Process.receive[{ty}]().unwrap();
    Domains.scalar{i}(picked) and Domains.scalar{i}(remaining)
        and picked == wanted and remaining == first"#
        )
    });
}

#[test]
fn child_actors_deliver_distinct_payload_domains_across_heaps() {
    let mut source = MAILBOX.to_string();
    for i in 0..DOMAINS.len() {
        let ty = super::caller_type(i);
        let tag = 900 + i;
        source.push_str(&format!(
            r#"pub spawn_{tag}(): Unit ->
    let parent = Process.receive[Process[{ty}]]().unwrap();
    let _sent = parent.send(Message.wrap[{ty}](Domains.left{i}()));
    parent.send(Message.wrap[{ty}](Domains.right{i}())).
"#
        ));
    }
    run_domains(&source, |i| {
        let ty = super::caller_type(i);
        let tag = 900 + i;
        format!(
            r#"let child = Process.entry[Process[{ty}]]({tag}).spawn();
    let owner = Process.current[{ty}]();
    let _sent = child.send(Message.wrap[Process[{ty}]](owner));
    let first = Process.receive[{ty}]().unwrap();
    let second = Process.receive[{ty}]().unwrap();
    let answer = if {{flag -> first; _ -> second}};
    Domains.scalar{i}(answer) and first == a and second == b"#
        )
    });
}

#[test]
fn selective_receives_infer_record_payloads_from_predicates() {
    run_domains(MAILBOX, |i| {
        let ty = super::caller_type(i);
        format!(
            r#"let first = if {{flag -> a; _ -> b}};
    let wanted = if {{flag -> b; _ -> a}};
    let _skip = queue[Letter[{ty}]](Letter {{item: first}});
    let _pick = queue[Letter[{ty}]](Letter {{item: wanted}});
    let picked = Process.receive_where((letter: Letter[{ty}]) ->
        letter.item == wanted).unwrap();
    let remaining = Process.receive[Letter[{ty}]]().unwrap();
    Domains.scalar{i}(picked.item) and Domains.scalar{i}(remaining.item)
        and picked.item == wanted and remaining.item == first"#
        )
    });
}

#[test]
fn open_mailboxes_keep_term_and_dynamic_payloads_distinct() {
    run_domains(MAILBOX, |_| {
        r#"let first = if {flag -> a; _ -> b};
    let second = if {flag -> b; _ -> a};
    let terms = Process.current[Term]();
    let dynamic = Process.current[Dynamic]();
    let _sent = terms.send(Message.wrap[Term](first));
    let _other = dynamic.send(Message.wrap[Dynamic](second));
    let right = Process.receive[Dynamic]().unwrap();
    let _parked = Process.yield_now();
    let left = Process.receive[Term]().unwrap();
    left == first and first == left and right == second and second == right
        and (left != second) == (first != second) and (first != right) == (first != second)
        and (left == right) == (first == second)"#
            .into()
    });
}

#[test]
fn mailboxes_reject_unrelated_same_shape_envelopes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let mut source = format!("import provider.Domains.\nimport std.core.Unit.\n{MAILBOX}");
    for i in 0..DOMAINS.len() {
        let ty = super::caller_type(i);
        source.push_str(&format!(
            r#"bad{i}(): Unit ->
    let owner = Process.current[Letter[{ty}]]();
    owner.send(Message.wrap[Reply[{ty}]](Reply {{item: Domains.left{i}()}})).
"#
        ));
    }
    fs::write(root.join("Reject.terls"), source + "Unit.\n").unwrap();
    let errors = run(root, &["check", "Reject.terls"], false);
    assert_eq!(
        errors
            .matches("no impl for trait method ProcessLike.send")
            .count(),
        DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn boxed_comparisons_keep_payload_identity_in_both_orders() {
    run_domains(
        r#"struct Open { left: Term, right: Dynamic }.
store(left: Term, right: Dynamic): Open -> Open {left: left, right: right}.
"#,
        |_| {
            r#"let first = if {flag -> a; _ -> b};
    let second = if {flag -> b; _ -> a};
    let boxed = store(first, second);
    let different = first != second;
    first == boxed.left and boxed.left == first
        and second == boxed.right and boxed.right == second
        and (first != boxed.right) == different and (boxed.left != second) == different
        and (second != boxed.left) == different and (boxed.right != first) == different"#
                .into()
        },
    );
}

/// Transfer a reply address and a managed payload together. Both copies
/// must remain usable after the actor that constructed the reply has exited.
#[test]
fn actor_round_trip_preserves_nested_addresses_and_payloads() {
    let mut source = format!(
        "{MAILBOX}struct Request[T] {{ target: Process[Reply[List[T]]], content: List[T] }}.\n"
    );
    for i in 0..DOMAINS.len() {
        let ty = super::caller_type(i);
        let tag = 940 + i;
        source.push_str(&format!(
            r#"pub spawn_{tag}(): Unit ->
    let request = Process.receive[Request[{ty}]]().unwrap();
    let _parked = Process.yield_now();
    request.target.send(Message.wrap[Reply[List[{ty}]]](Reply {{item: request.content.reverse()}})).
"#
        ));
    }
    run_domains(&source, |i| {
        let ty = super::caller_type(i);
        let tag = 940 + i;
        format!(
            r#"let child = Process.entry[Request[{ty}]]({tag}).spawn();
    let owner = Process.current[Reply[List[{ty}]]]();
    let items = if {{flag -> [a, b]; _ -> [b, a]}};
    let sent = Request {{target: owner, content: items}};
    let _sent = child.send(Message.wrap[Request[{ty}]](sent));
    let reply = Process.receive[Reply[List[{ty}]]]().unwrap();
    let _parked = Process.yield_now();
    Domains.items{i}(reply.item) and reply.item == items.reverse()
        and sent.content == (if {{flag -> [a, b]; _ -> [b, a]}})"#
        )
    });
}

#[test]
fn list_messages_retain_their_element_domain() {
    run_domains(MAILBOX, |i| {
        let ty = super::caller_type(i);
        format!(
            r#"let values = if {{flag -> [a, b]; _ -> [b, a]}};
    let _sent = queue[List[{ty}]](values);
    let result = Process.receive[List[{ty}]]().unwrap();
    let _parked = Process.yield_now();
    Domains.items{i}(result) and result == values"#
        )
    });
}

#[test]
fn generic_list_fields_retain_their_element_domain() {
    let source = format!("{MAILBOX}struct Batch[T] {{ items: List[T] }}.\n");
    run_domains(&source, |i| {
        let ty = super::caller_type(i);
        format!(
            r#"let values = if {{flag -> [a, b]; _ -> [b, a]}};
    let _sent = queue[Batch[{ty}]](Batch {{items: values}});
    let result = Process.receive[Batch[{ty}]]().unwrap();
    let _parked = Process.yield_now();
    Domains.items{i}(result.items) and result.items == values"#
        )
    });
}

#[test]
fn list_messages_keep_term_and_dynamic_selectors_distinct() {
    run_domains(MAILBOX, |_| {
        r#"let first = if {flag -> a; _ -> b};
    let second = if {flag -> b; _ -> a};
    let terms = Process.current[Term]();
    let dynamic = Process.current[Dynamic]();
    let _sent = terms.send(Message.wrap[Term](first));
    let _other = dynamic.send(Message.wrap[Dynamic](second));
    let x = Process.receive[Term]().unwrap();
    let y = Process.receive[Dynamic]().unwrap();
    let _terms = queue[List[Term]]([x]);
    let _dynamic = queue[List[Dynamic]]([y]);
    let right = Process.receive[List[Dynamic]]().unwrap();
    let _parked = Process.yield_now();
    let left = Process.receive[List[Term]]().unwrap();
    left == [x] and right == [y] and x == first and y == second"#
            .into()
    });
}

#[test]
fn explicit_open_record_literals_box_the_checked_fields() {
    run_domains(MAILBOX, |_| {
        r#"let first = if {flag -> a; _ -> b};
    let second = if {flag -> b; _ -> a};
    let _sent = queue[Letter[Term]](Letter {item: first});
    let _other = queue[Letter[Dynamic]](Letter {item: second});
    let y = Process.receive[Letter[Dynamic]]().unwrap();
    let _parked = Process.yield_now();
    let x = Process.receive[Letter[Term]]().unwrap();
    x.item == first and y.item == second"#
            .into()
    });
}

#[path = "receivers/nested.rs"]
mod nested;

#[test]
fn sending_a_named_record_preserves_the_producers_list_layout() {
    let source = format!("{MAILBOX}struct Batch[T] {{ items: List[T] }}.\n");
    run_domains(&source, |i| {
        let ty = super::caller_type(i);
        format!(
            r#"let values = if {{flag -> [a, b]; _ -> [b, a]}};
    let batch = Batch {{items: values}};
    let _sent = queue[Batch[{ty}]](batch);
    let result = Process.receive[Batch[{ty}]]().unwrap();
    let _parked = Process.yield_now();
    Domains.items{i}(result.items) and result.items == values
        and batch.items == (if {{flag -> [a, b]; _ -> [b, a]}})"#
        )
    });
}

/// Provider selection must survive the final call rewrite inside a lambda,
/// including its suspension and its use of a generic constructor.
#[test]
fn selected_receiver_under_a_suspended_guard_keeps_the_imported_owner() {
    run_with_modules(
        &[
            ("Operands", OPERANDS),
            (
                "Decoy",
                r#"module provider.Decoy.
pub combine[T](left: T, right: T): T -> right.
"#,
            ),
        ],
        r#"import provider.Operands.{Operand, pack}.
import provider.Decoy.
import std.vm.Process.
choose[T](left: Operand[T], right: T, flag: Bool): T ->
    let pick = ((item: T) ->
        let _pause = Process.yield_now();
        if { flag -> left.combine(item); _ -> Decoy.combine(left.combine(item), item) });
    pick(right).
"#,
        |i| {
            format!(
                r#"let result = choose(pack(a), b, flag);
    Domains.scalar{i}(result) and result == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn selected_receiver_under_local_and_qualified_results() {
    run_with_modules(
        &[("Operands", OPERANDS)],
        r#"import provider.Operands.
pack[T](first: T, second: T): Operands.Operand[T] -> Operands.pack(second).
"#,
        |i| {
            format!(
                r#"let first = Operands.pack(a).combine(b);
    let second = pack(a, b).combine(a);
    Domains.scalar{i}(first) and Domains.scalar{i}(second)
        and first == a and second == b"#
            )
        },
    );
}

fn projected_lists(body: &str) {
    let mut source = String::from("import std.vm.{Bytes, BitString}.\nimport std.core.Option.{Option, Some, None}.\nimport std.core.Result.{Result, Ok, Err}.\nstruct Batch[T] { items: List[T] }.\n");
    for i in 0..DOMAINS.len() {
        let ty = super::caller_type(i);
        source.push_str(&format!(
            "read{i}(flag: Bool, batch: Batch[{ty}]): List[{ty}] -> {body}.\n"
        ));
    }
    run_domains(&source, |i| {
        format!(
            r#"let values = if {{flag -> [a, b]; _ -> [b, a]}};
    let batch = Batch {{items: values}};
    let items = read{i}(flag, batch);
    Domains.items{i}(items) and items == values"#
        )
    });
}

#[test]
fn generic_list_fields_through_private_projections() {
    projected_lists("batch.items");
}

#[test]
fn generic_list_fields_in_case_arm_bindings() {
    projected_lists(
        "case {flag, batch} {{true, item} -> item.items; {false, batch} -> batch.items}",
    );
}

#[test]
fn generic_list_fields_in_destructured_locals() {
    projected_lists("let {_, item} = {flag, batch}; item.items");
}

#[test]
fn generic_list_fields_in_record_patterns() {
    projected_lists("case batch {Batch {items: values} -> values}");
}

#[test]
fn generic_list_fields_after_protected_evaluation() {
    projected_lists("try batch {batch -> batch.items catch _ -> batch.items}");
}

#[test]
fn selected_receiver_under_a_protected_pattern_uses_the_payload() {
    run_with_modules(
        &[("Operands", OPERANDS)],
        "import provider.Operands.{Operand, pack}.\n",
        |i| {
            format!(
                r#"let value = if {{flag -> a; _ -> b}};
    let result = try pack(value) {{value -> value.combine(b) catch _ -> a}};
    Domains.scalar{i}(result) and result == value"#
            )
        },
    );
}

#[test]
fn selected_receiver_under_generators_uses_each_local_owner() {
    run_with_modules(
        &[("Operands", OPERANDS)],
        "import provider.Operands.{Operand, pack}.\n",
        |i| {
            format!(
                r#"let values = if {{flag -> [a, b]; _ -> [b, a]}};
    let inputs = [pack(item) | item <- values];
    let results = [entry.combine(a) | entry <- inputs];
    Domains.items{i}(results) and results == values"#
            )
        },
    );
}

#[test]
fn same_named_records_keep_distinct_field_positions_across_providers() {
    run_with_modules(
        &[
            (
                "Left",
                r#"module provider.Left.
pub struct Envelope[T] { value: T, mark: Bool }.
pub pack[T](v: T): Envelope[T] -> Envelope {value: v, mark: true}.
pub struct Pair[T] { first: Envelope[T], second: Envelope[T] }.
pub pair[T](a: T, b: T): Pair[T] -> Pair {first: pack(a), second: pack(b)}.
"#,
            ),
            (
                "Right",
                r#"module provider.Right.
pub struct Envelope[T] { mark: Bool, value: T }.
pub pack[T](v: T): Envelope[T] -> Envelope {mark: false, value: v}.
"#,
            ),
        ],
        "import provider.{Left, Right}.\n",
        |i| {
            format!(
                r#"let input = if {{flag -> a; _ -> b}};
    let other = if {{flag -> b; _ -> a}};
    let left = Left.pack(input);
    let right = Right.pack(other);
    let pair = Left.pair(List(input), List(other));
    left.mark and right.mark == false
        and pair.first.value == List(input) and pair.second.value == List(other)
        and Domains.scalar{i}(left.value) and left.value == input
        and Domains.scalar{i}(right.value) and right.value == other"#
            )
        },
    );
}

#[test]
fn receiver_and_function_inference_agree_on_nested_union_payloads() {
    run_with_modules(
        &[(
            "Entry",
            r#"module provider.Entry.
pub type Selected[V] = {Atom["selected"], value: V}.
pub type Choice[V] = Selected[V] | Atom["absent"].
pub struct Entry[K, V] { key: K, choice: Choice[V] }.
pub store[K, V](key: K, choice: Choice[V]): Entry[K, V] ->
    Entry {key: key, choice: choice}.
pub (entry: Entry[K, V]) read(other: V): V ->
    case entry.choice { Selected(v) -> v; _ -> other }.
pub unpack[K, V](entry: Entry[K, V], other: V): {K, V} ->
    {entry.key, entry.read(other)}.
"#,
        )],
        "import provider.Entry.{Entry, Selected, store, unpack}.\n",
        |i| {
            format!(
                r#"let choice = if {{flag -> Selected(a); _ -> Atom["absent"]}};
    let entry = store("key", choice);
    let direct = entry.read(b);
    let {{key, result}} = unpack(entry, b);
    key == "key" and Domains.scalar{i}(result) and result == direct
        and direct == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}
