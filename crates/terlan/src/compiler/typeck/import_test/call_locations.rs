use super::*;

/// A selected import can be far from the mismatch. Named arguments and
/// omitted defaults must not shift the highlighted expression.
#[test]
fn argument_locations_follow_source_order() {
    let provider = r#"
module fixtures.Render.
pub render[T](first: T, separator: String = " ", last: Int = 0): T.
"#;
    for call in [
        r#"render("ok", " ", "wrong")"#,
        r#"render(last = "wrong", first = "ok")"#,
    ] {
        let source = format!(
            "module example.\nimport fixtures.Render.{{render}}.\npub answer(): String -> {call}.\n"
        );
        let diagnostics = check_syntax_output_with_interface(&source, provider);
        let diagnostic = diagnostics
            .iter()
            .find(|d| d.message.contains("expected Int found Binary"))
            .unwrap_or_else(|| panic!("{diagnostics:?}"));
        let span = diagnostic.span;
        assert_eq!(&source[span.start..span.end], r#""wrong""#);
    }
}

/// Keep the receiver and candidate identities on the failing call inside a
/// larger expression. Both receivers use the same generic constructor.
#[test]
fn receiver_mismatch_selects_the_applied_call() {
    let provider = r#"
module fixtures.Window.
pub struct Window[T] { sample: T }.
pub (window: Window[Int]) count(): Int -> window.sample.
"#;
    let source = "module example.\nimport fixtures.Window.{Window, count}.\npub read(window: Window[String]): Int -> 1 + window.count().\n";
    let diagnostics = check_syntax_output_with_interface(source, provider);
    let diagnostic = diagnostics
        .iter()
        .find(|d| d.message.contains("no receiver method"))
        .unwrap_or_else(|| panic!("{diagnostics:?}"));
    let span = diagnostic.span;
    assert_eq!(&source[span.start..span.end], "window.count()");
    assert!(
        diagnostic.message.contains("Window[Binary]") && diagnostic.message.contains("Window[Int]"),
        "{diagnostic:?}"
    );
}

/// A matching receiver must not hide an ordinary value argument error.
#[test]
fn imported_method_points_to_the_wrong_argument() {
    let provider = r#"
module fixtures.Invoice.
pub struct Invoice { total: Int }.
pub (invoice: Invoice) charge(multiplier: Int = 1, extra: Int = 0): Int ->
    invoice.total * multiplier + extra.
"#;
    for call in [
        r#"invoice.charge(1, "wrong")"#,
        r#"invoice.charge(extra = "wrong", multiplier = 1)"#,
        r#"invoice.charge(extra = "wrong")"#,
    ] {
        let source = format!(
            "module example.\nimport fixtures.Invoice.{{Invoice, charge}}.\npub bill(invoice: Invoice): Int -> {call}.\n"
        );
        let diagnostics = check_syntax_output_with_interface(&source, provider);
        let diagnostic = diagnostics
            .iter()
            .find(|d| d.message.contains("expected Int found Binary"))
            .unwrap_or_else(|| panic!("{call}: {diagnostics:?}"));
        assert_eq!(
            &source[diagnostic.span.start..diagnostic.span.end],
            r#""wrong""#
        );
        assert!(!diagnostics
            .iter()
            .any(|d| d.message.contains("no receiver method")));
    }
}

/// The subject can be a later parameter and appear first in a named call.
#[test]
fn structural_evidence_errors_point_to_each_supplied_record() {
    let provider = r#"
module fixtures.Payroll.
pub hourly[Card => {rate: Int}](hours: Int, card: Card): Int -> hours * card.rate.
"#;
    let source = r#"
module example.
import fixtures.Payroll.{hourly}.
struct Missing { hours: Int }.
struct Unscaled { rate: String }.
pub missing(value: Missing): Int -> hourly(40, value).
pub unscaled(other: Unscaled): Int -> hourly(card = other, hours = 40).
"#;
    let diagnostics = check_syntax_output_with_interface(source, provider);
    for (record, argument) in [("Missing", "value"), ("Unscaled", "other")] {
        let diagnostic = diagnostics
            .iter()
            .find(|d| d.message.contains(record) && d.message.contains("field `rate`"))
            .unwrap_or_else(|| panic!("{record}: {diagnostics:?}"));
        assert_eq!(diagnostic.span.start, source.rfind(argument).unwrap());
        assert_eq!(
            &source[diagnostic.span.start..diagnostic.span.end],
            argument
        );
        if record == "Unscaled" {
            assert!(
                diagnostic.message.contains("type Int, found Binary"),
                "{diagnostic:?}"
            );
        }
    }
}
