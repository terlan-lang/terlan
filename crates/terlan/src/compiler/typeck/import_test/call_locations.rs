use super::*;

#[test]
fn failed_trait_receiver_does_not_invent_a_result_type() {
    let source = r#"
module probe.Chain.
pub struct Caption { content: String }.
pub struct Reading { value: Int }.
pub struct Flag { set: Bool }.
pub struct Selection { value: Int }.
pub trait Measure[T] {
    (value: T) measure(): Reading.
}.
pub impl Measure for Reading {
    (value: Reading) measure(): Reading -> value.
}.
pub (value: Reading) matches(n: Int): Flag ->
    Flag(set = value.value == n).
pub select(value: Selection): Bool -> true.
pub check(text: Caption): Bool -> select(text.measure().matches(3)).
"#;
    let diagnostics = check_syntax_output(source);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(
        diagnostics[0].message.contains("measure"),
        "{diagnostics:?}"
    );

    // A real receiver still reports the incompatible result of matches.
    let valid_receiver = source.replace("text: Caption", "text: Reading");
    let errors = check_syntax_output(&valid_receiver);
    assert!(
        errors
            .iter()
            .any(|d| d.message.contains("Selection") && d.message.contains("Flag")),
        "{errors:?}"
    );
}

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

/// Calling an absent method and reading an absent field are distinct errors.
#[test]
fn missing_method_on_a_local_record_points_to_the_invocation() {
    let source = "module example. pub struct Reading { value: Int }.\n\
        pub measure(reading: Reading): Int -> 1 + reading.missing().";
    let diagnostics = check_syntax_output_with_interface(source, "module fixtures.Empty.");
    let error = diagnostics
        .iter()
        .find(|d| d.message.contains("no receiver method `missing`"))
        .unwrap_or_else(|| panic!("{diagnostics:?}"));
    assert_eq!(
        &source[error.span.start..error.span.end],
        "reading.missing()"
    );
    assert!(!diagnostics
        .iter()
        .any(|d| d.message.contains("unknown field")));
    let read = source.replace("missing()", "missing");
    let diagnostics = check_syntax_output_with_interface(&read, "module fixtures.Empty.");
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("unknown field missing")),
        "{diagnostics:?}"
    );
    assert!(!diagnostics
        .iter()
        .any(|d| d.message.contains("no receiver method")));
}

/// A nominal result can be visible even though the provider's methods are not.
#[test]
fn missing_method_on_a_provider_result_preserves_the_qualified_owner() {
    let provider = "module fixtures.Sensor. pub struct Sensor[T] { value: T }.\n\
        pub (sensor: Sensor[Int]) count(): Int -> sensor.value.";
    let gateway = "module fixtures.Feed. import fixtures.Sensor.{Sensor}.\n\
        pub latest(): Sensor[Int] -> Sensor { value: 1 }.";
    let source = "module example. import fixtures.Feed.{latest}.\n\
        pub read(): Int -> 1 + latest().absent().";
    let diagnostics = check_syntax_output_with_interfaces(source, &[provider, gateway]);
    let error = diagnostics
        .iter()
        .find(|d| d.message.contains("no receiver method `absent`"))
        .unwrap_or_else(|| panic!("{diagnostics:?}"));
    assert_eq!(
        &source[error.span.start..error.span.end],
        "latest().absent()"
    );
    assert!(error.message.contains("fixtures.Sensor"), "{error:?}");
    let imported = source
        .replace("absent()", "count()")
        .replace("pub read", "import fixtures.Sensor.{count}.\npub read");
    let diagnostics = check_syntax_output_with_interfaces(&imported, &[provider, gateway]);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Missing calls on opaque entries should point to the call even without a field table.
#[test]
fn missing_method_on_opaque_result_points_to_the_call() {
    let provider = "module fixtures.Job. pub opaque type Entry[T]. pub entry(): Entry[Int].";
    let source = "module example. import fixtures.Job.\n\
        pub start(): Int -> Job.entry().launch().";
    let diagnostics = check_syntax_output_with_interface(source, provider);
    let error = diagnostics
        .iter()
        .find(|d| d.message.contains("no receiver method `launch`"))
        .unwrap_or_else(|| panic!("{diagnostics:?}"));
    assert_eq!(
        &source[error.span.start..error.span.end],
        "Job.entry().launch()"
    );
    assert!(error.message.contains("Entry"), "{error:?}");
    let read = source.replace("launch()", "launch");
    let diagnostics = check_syntax_output_with_interface(&read, provider);
    assert!(diagnostics
        .iter()
        .any(|d| d.message.contains("field access requires struct receiver")));
}

#[test]
fn imported_receiver_reports_missing_key_on_the_supplied_record() {
    let provider = r#"
module fixtures.Storage.
pub type Key = {tenant: String, depot: String}.
pub struct Item { id: Int }.
pub (item: Item) attach(key: Key): Int -> item.id.
"#;
    let source = r#"
module example.
import fixtures.Storage.{Item, attach}.
pub assign(item: Item): Int -> item.attach({project: "demo", code: "cup"}).
"#;
    let diagnostics = check_syntax_output_with_interface(source, provider);
    let diagnostic = diagnostics
        .iter()
        .find(|d| d.message.contains("missing required map field `tenant`"))
        .unwrap_or_else(|| panic!("{diagnostics:?}"));
    assert!(diagnostic.message.contains("project") && diagnostic.message.contains("code"));
    assert_eq!(
        &source[diagnostic.span.start..diagnostic.span.end],
        r#"{project: "demo", code: "cup"}"#
    );
}

#[test]
fn imported_calls_report_declared_record_and_scope_types_at_the_argument() {
    let provider = r#"
module fixtures.Storage.
pub type Stock = {project: String}.
pub type Depot = {tenant: String}.
pub struct Values[S, V] { scope: S, value: V }.
pub assign(parent: Depot): Bool -> true.
pub contains[T](values: Values[String, T]): Bool -> true.
"#;
    let source = r#"
module example.
import fixtures.Storage.
import fixtures.Storage.{Stock, Values}.
pub wrong_parent(row: Stock): Bool -> Storage.assign(row).
pub wrong_scope(set: Values[Int, String]): Bool -> Storage.contains(set).
"#;
    let diagnostics = check_syntax_output_with_interface(source, provider);
    for (argument, expected, actual) in [
        ("row", "Depot", "Stock"),
        ("set", "Values[String, T]", "Values[Int, String]"),
    ] {
        let diagnostic = diagnostics
            .iter()
            .find(|d| &source[d.span.start..d.span.end] == argument)
            .unwrap_or_else(|| panic!("{diagnostics:?}"));
        assert!(diagnostic.message.contains(expected), "{diagnostic:?}");
        assert!(diagnostic.message.contains(actual), "{diagnostic:?}");
        if argument == "row" {
            assert!(diagnostic.message.contains("tenant"), "{diagnostic:?}");
        }
    }
}
