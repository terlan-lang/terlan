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
        "import provider.Service.{dispatch}.\n",
        |i| {
            format!(
                r#"let selected = if {{ flag -> a; _ -> b }};
    let answer = dispatch(selected).output().combine(b);
    Domains.scalar{i}(answer) and answer == selected"#
            )
        },
    );
}

#[test]
fn same_named_generic_receivers_dispatch_by_owner() {
    fn provider(name: &str, body: &str) -> String {
        format!(
            r#"module provider.{name}.
pub struct Envelope[T] {{ value: T }}.
pub pack[T](value: T): Envelope[T] -> Envelope {{value: value}}.
pub (item: Envelope[T]) pick(other: T): T -> {body}.
"#
        )
    }
    run_with_modules(
        &[
            ("First", &provider("First", "item.value")),
            ("Second", &provider("Second", "other")),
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
    Domains.scalar{i}(result) and result == selected"#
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
