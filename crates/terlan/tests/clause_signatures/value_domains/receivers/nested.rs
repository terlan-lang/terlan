//! Combine container layout, typed mailbox selection and resumption.
use super::{super::caller_type, run_domains, MAILBOX};

fn nested_envelope(layout: &str, value: &str, subject: &str, pattern: &str) {
    let source = format!(
        "import std.collections.Map.\n{MAILBOX}struct Envelope[T] {{ content: {layout} }}.\n"
    );
    run_domains(&source, |i| {
        let ty = caller_type(i);
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let _sent = queue[Envelope[{ty}]](Envelope {{content: {value}}});
    let reply = Process.receive[Envelope[{ty}]]().unwrap();
    let _parked = Process.yield_now();
    case reply.content{subject} {{ {pattern} -> Domains.scalar{i}(item) and item == chosen; _ -> false }}"#
        )
    });
}

#[test]
fn nested_mailbox_optional() {
    nested_envelope("Option[T]", "Some(chosen)", "", "Some(item)");
}

#[test]
fn nested_mailbox_result() {
    nested_envelope("Result[T, String]", "Ok(chosen)", "", "Ok(item)");
}

#[test]
fn nested_mailbox_map() {
    nested_envelope("Map[Int, T]", "Map({1, chosen})", ".get(1)", "Some(item)");
}

#[test]
fn nested_mailbox_tuple() {
    nested_envelope("{Bool, T}", "{true, chosen}", "", "{true, item}");
}

#[test]
fn nested_mailbox_error_branch() {
    nested_envelope(
        "Result[String, Option[{Bool, T}]]",
        "Err(Some({true, chosen}))",
        "",
        "Err(Some({true, item}))",
    );
}

#[test]
fn nested_mailbox_distinguishes_open_domains_for_identical_payloads() {
    run_domains(MAILBOX, |_| {
        r#"let first = if {flag -> a; _ -> b};
    let second = if {flag -> b; _ -> a};
    let _a = queue[Letter[Term]](Letter {item: first});
    let _b = queue[Letter[Dynamic]](Letter {item: second});
    let x = Process.receive[Letter[Term]]().unwrap();
    let y = Process.receive[Letter[Dynamic]]().unwrap();
    let _left = queue[Option[Term]](Some(x.item));
    let _right = queue[Option[Dynamic]](Some(y.item));
    let dynamic = Process.receive[Option[Dynamic]]().unwrap();
    let _parked = Process.yield_now();
    let term = Process.receive[Option[Term]]().unwrap();
    case {term, dynamic} {
        {Some(left), Some(right)} -> left == first and right == second;
        _ -> false
    }"#
        .into()
    });
}
