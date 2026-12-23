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
