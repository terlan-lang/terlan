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
