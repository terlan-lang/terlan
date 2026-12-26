//! Exercise both exits of a protected operation with distinct typed results.
use super::run_domains;

fn check(declarations: &str, expression: &str) {
    run_domains(declarations, |i| {
        format!(
            r#"let divisor = if {{flag -> 2; _ -> 0}};
    let expected = if {{flag -> a; _ -> b}};
    let answer = {expression};
    Domains.scalar{i}(answer) and answer == expected"#
        )
    });
}

#[test]
fn checked_recovery_preserves_value_domains() {
    check(
        r#"recover[T](a: T, b: T, divisor: Int): T ->
    try 84 div divisor {
        value -> if {value == 42 -> a; _ -> b}
    catch
        _ -> b
    after
        0 -> 7
    }.
"#,
        "recover(a, b, divisor)",
    );
}

#[test]
fn checked_callback_recovery_preserves_value_domains() {
    check(
        r#"recover[T](divisor: Int, f: (Bool) -> T): T ->
    try 84 div divisor {
        value -> f(value == 42)
    catch
        _ -> f(false)
    after
        0 -> 7
    }.
"#,
        "recover(divisor, (ok) -> if {ok -> a; _ -> b})",
    );
}

#[test]
fn protected_callback_results_preserve_value_domains() {
    check(
        r#"protect[T](flag: Bool, f: (Bool) -> T): T ->
    try f(flag) { value -> value catch _ -> f(false) }.
"#,
        "protect(divisor == 2, (ok) -> if {ok -> a; _ -> b})",
    );
}

#[test]
fn yielding_protected_callbacks_preserve_value_domains() {
    check(
        r#"import std.vm.Process.
bounce[T](v:T):T -> let _parked = Process.yield_now(); v.
protect[T](flag: Bool, f: (Bool) -> T): T ->
    try f(flag) { value -> value catch _ -> f(false) }.
"#,
        "protect(divisor == 2, (ok) -> bounce(if {ok -> a; _ -> b}))",
    );
}

#[test]
fn yielding_success_and_handler_callbacks_preserve_value_domains() {
    check(
        r#"import std.vm.Process.
bounce[T](v:T):T -> let _parked = Process.yield_now(); v.
recover[T](divisor: Int, f: (Bool) -> T): T ->
    try 84 div divisor {
        value -> f(value == 42)
    catch
        _ -> f(false)
    after
        0 -> 7
    }.
"#,
        "recover(divisor, (ok) -> bounce(if {ok -> a; _ -> b}))",
    );
}

#[test]
fn resumed_failures_and_cleanup_preserve_value_domains() {
    check(
        r#"import std.vm.Process.
divide(divisor: Int): Int ->
    let _first = Process.yield_now();
    let _second = Process.yield_now();
    84 div divisor.
recover[T](divisor: Int, a: T, b: T): T ->
    try divide(divisor) {
        value -> if {value == 42 -> a; _ -> b}
    catch
        _ -> b
    after
        0 -> Process.yield_now()
    }.
"#,
        "recover(divisor, a, b)",
    );
}

#[test]
fn handler_failure_unwinds_after_cleanup_across_value_domains() {
    check(
        r#"import std.vm.Process.
divide(divisor: Int): Int ->
    let _parked = Process.yield_now();
    84 div divisor.
inner[T](divisor: Int, a: T): T ->
    try divide(divisor) {
        _ -> a
    catch
        _ -> if {divide(divisor) == 42 -> a; _ -> a}
    after
        0 -> Process.yield_now()
    }.
outer[T](divisor: Int, a:T, b:T): T ->
    try inner(divisor, a) { value -> value catch _ -> b }.
"#,
        "outer(divisor, a, b)",
    );
}

#[test]
fn cleanup_sends_one_message_on_each_exit() {
    run_domains(
        r#"import std.vm.{Message, Process}.
divide(divisor: Int): Int ->
    let _parked = Process.yield_now();
    84 div divisor.
mark(value: Int): Unit ->
    let owner = Process.current[Int]();
    owner.send(Message.wrap[Int](value)).
recover[T](divisor: Int, a:T, b:T): T ->
    try divide(divisor) { _ -> a catch _ -> b after 0 -> mark(41) }.
"#,
        |i| {
            format!(
                r#"let divisor = if {{flag -> 2; _ -> 0}};
    let answer = recover(divisor, a, b);
    let _sentinel = mark(42);
    let first = Process.receive[Int]().unwrap();
    let second = if {{first == 41 -> Process.receive[Int]().unwrap(); _ -> 0}};
    first == 41 and second == 42 and Domains.scalar{i}(answer)
        and answer == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn nested_recovery_resumes_with_typed_locals_across_value_domains() {
    check(
        r#"import std.vm.Process.
keep[T](v: T): T -> let _parked = Process.yield_now(); v.
divide(divisor: Int): Int ->
    let _parked = Process.yield_now();
    84 div divisor.
recover[T](divisor: Int, a: T, b: T): T ->
    let kept = keep(a);
    let selected = try divide(divisor) {
        42 -> kept;
        _ -> b
    catch
        _ -> b
    after
        0 -> Process.yield_now()
    };
    let _again = Process.yield_now();
    selected.
"#,
        "recover(divisor, a, b)",
    );
}

#[test]
fn nested_protection_in_case_arms_keeps_payloads_across_value_domains() {
    check(
        r#"import std.vm.Process.
divide(divisor: Int): Int ->
    let _parked = Process.yield_now();
    84 div divisor.
recover[T](divisor: Int, values: {T, T}): T ->
    case values {
        {yes, no} -> try divide(divisor) { _ -> yes catch _ -> no }
    }.
"#,
        "recover(divisor, {a, b})",
    );
}

#[test]
fn cleanup_failure_bypasses_local_handler_across_value_domains() {
    check(
        r#"import std.vm.Process.
divide(divisor: Int): Int ->
    let _parked = Process.yield_now();
    84 div divisor.
guarded[T](divisor: Int, yes: T): T ->
    try divide(2) { _ -> yes catch _ -> yes after 0 -> divide(divisor) }.
recover[T](divisor: Int, a: T, b: T): T ->
    try guarded(divisor, a) { value -> value catch _ -> b }.
"#,
        "recover(divisor, a, b)",
    );
}

fn optional_exit(success: &str, failure: &str, fallback: &str) {
    check(
        &format!(
            r#"import std.vm.Process.
import std.core.Option.{{None, Some}}.
divide(divisor: Int): Int -> let _parked = Process.yield_now(); 84 div divisor.
recover[T](divisor: Int, a: T, b: T): T ->
    let item = try divide(divisor) {{
        _ -> {success}
    catch
        _ -> {failure}
    }};
    case item {{ Some(value) -> value; _ -> {fallback} }}.
"#
        ),
        "recover(divisor, a, b)",
    );
}

#[test]
fn handler_none_inherits_the_success_payload_across_value_domains() {
    optional_exit("Some(a)", "None", "b");
}

#[test]
fn success_none_inherits_the_handler_payload_across_value_domains() {
    optional_exit("None", "Some(b)", "a");
}

#[test]
fn nested_result_arms_preserve_value_domains() {
    check(
        r#"import std.vm.Process.
import std.core.Result.{Err, Ok}.
divide(divisor: Int): Int -> let _parked = Process.yield_now(); 84 div divisor.
recover[T](divisor: Int, a: T, b: T): T ->
    let item = try divide(divisor) {
        _ -> Ok(a)
    catch
        _ -> Err(b)
    };
    case item { Ok(value) -> value; Err(reason) -> reason }.
"#,
        "recover(divisor, a, b)",
    );
}

#[test]
fn mixed_short_circuit_when_keeps_both_typed_exits() {
    check(
        r#"import std.system.Arguments.
choose[T](n: Int, a: T, b: T): T ->
    when {
        true <- (n != 0 and Arguments.count() == 0)
            or (n == 0 and Arguments.count() > 0)
    } else { _ -> b };
    a.
"#,
        "choose(divisor, a, b)",
    );
}

#[test]
fn mixed_short_circuit_if_keeps_both_typed_exits() {
    check(
        r#"import std.system.Arguments.
choose[T](n: Int, a: T, b: T): T ->
    if {
        (n != 0 or Arguments.count() > 0) and Arguments.count() == 0 -> a;
        _ -> b
    }.
"#,
        "choose(divisor, a, b)",
    );
}
