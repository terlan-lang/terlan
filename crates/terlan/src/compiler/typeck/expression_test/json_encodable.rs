use super::*;

#[test]
fn json_encodable_accepts_every_supported_union_member() {
    let diagnostics = check_syntax_output(
        r#"
module fixture.JsonUnions.
import std.data.Json.
import std.collections.List.
import std.core.String.
pub records(): Json -> Json.encode({data: [{id: 1, title: "first"}, {id: 100, title: "second"}]}).
pub mixed(): Json -> Json.encode([1, "two", true, {name: "object"}]).
pub scalar(value: Int | String): Json -> Json.encode(value).
pub type Box[T] = {value: T}.
pub nested(value: Box[Box[Int]]): Json -> Json.encode(value).
pub concatenated(): Json ->
    let first = [{id: 1, title: "first"}, {id: 100, title: "second"}];
    let second = [{id: 200, title: "third"}];
    Json.encode({data: first.concat(second)}).
"#,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn json_encodable_rejects_a_union_with_an_unsupported_member() {
    for unsupported in ["Callback", "Atom", "Unit"] {
        let diagnostics = check_syntax_output(&format!(
            r#"
module fixture.InvalidJsonUnion.
import std.data.Json.
pub type Callback = (Int) -> Int.
pub encode(value: Int | {unsupported}): Json -> Json.encode(value).
"#
        ));
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.contains("has no JSON encoding")),
            "{unsupported}: {diagnostics:?}"
        );
    }
}

#[test]
fn json_encodable_rejects_recursive_aliases_without_unbounded_expansion() {
    for body in ["Int | List[Tree]", "{children: List[Tree]}"] {
        let diagnostics = check_syntax_output(&format!(
            r#"
module fixture.RecursiveJson.
import std.data.Json.
pub type Tree = {body}.
pub encode(value: Tree): Json -> Json.encode(value).
"#
        ));
        assert!(
            diagnostics.iter().any(
                |d| d.message.contains("recursive type") && d.message.contains("JSON encoding")
            ),
            "{body}: {diagnostics:?}"
        );
    }
}

#[test]
fn constructor_requires_the_named_json_witness_at_each_call() {
    let source = r#"
module example.Encoded.
import std.data.Json.
import std.data.Json.JsonEncodable.
pub struct Encoded[T] { original: T, encoded: Json }.
pub constructor Encoded[T] {
    (value: JsonEncodable[T]): Encoded[T] ->
        Encoded { original: value, encoded: Json.encode(value) }
}.
pub good(): Encoded[Int] -> Encoded(3).
"#;
    let diagnostics = check_syntax_output(source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let diagnostics = check_syntax_output(&format!(
        "{source}\npub bad(value: (Int) -> Int): Encoded[(Int) -> Int] -> Encoded(value)."
    ));
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("has no JSON encoding")),
        "{diagnostics:?}"
    );
}
