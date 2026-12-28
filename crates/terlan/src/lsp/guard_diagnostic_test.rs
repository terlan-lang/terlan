use std::str::FromStr;
use tower_lsp_server::ls_types::Uri;

use super::document::OpenDocuments;

/// Verifies comprehension lift diagnostics reach editor snapshots unchanged.
#[test]
fn open_document_reports_conflicting_comprehension_guard_containers() {
    let store = OpenDocuments::default();
    let uri = Uri::from_str("file:///tmp/comprehension-guard-diagnostic.terl").expect("uri");
    store.open(
        uri.clone(),
        r#"
module comprehension_guard_diagnostic.

pub type First[T] = {Atom["first"], value: T}.
pub type Second[T] = {Atom["second"], value: T}.
pub trait GuardResult[R, F[_]] { into_guard(result: R): F[Bool]. }.
pub impl GuardResult[First[Bool], First] for First[Bool] {
    into_guard(result: First[Bool]): First[Bool] -> result.
}.
pub impl GuardResult[Second[Bool], Second] for Second[Bool] {
    into_guard(result: Second[Bool]): Second[Bool] -> result.
}.
first(value: Bool): First[Bool] -> First(value).
second(value: Bool): Second[Bool] -> Second(value).
pub values(items: List[Int]): Dynamic ->
    [value | value <- items, first(value > 0), second(value < 10)].
"#
        .to_string(),
        1,
        "terlan".to_string(),
    );

    let document = store.snapshot(&uri).expect("document");
    assert!(document.parse_ok);
    assert!(document.resolve_diagnostics.is_empty());
    assert!(document
        .type_diagnostics
        .iter()
        .any(|diagnostic| diagnostic.message.contains("conflicting lift containers")));
}
