use super::*;

#[test]
fn record_union_patterns_retain_all_matching_generic_payloads() {
    let prefix = "module fixture.GenericAlternatives. pub struct Value[T] { item: T }.";
    let body = "case value { Value { item: item } -> item }";
    let diagnostics = check_syntax_output(&format!(
        "{prefix}
pub payload(value: Value[Int] | Value[String]): Int | String -> {body}."
    ));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let diagnostics = check_syntax_output(&format!(
        "{prefix}
pub payload(value: Value[Int] | Value[String]): Int -> {body}."
    ));
    assert!(
        !diagnostics.is_empty(),
        "union payload narrowed to first candidate"
    );
}

#[test]
fn record_union_patterns_preserve_imported_identity_and_field_types() {
    let provider = "module fixture.Provider. pub struct Failure[T] { detail: T }.";
    let other = "module fixture.Other. pub struct Failure { detail: String }.";
    let prefix = "module fixture.Consumer. import fixture.Provider.{Failure as Problem}. import fixture.Other.{Failure as OtherProblem}. pub type Missing.";
    let diagnostics = check_syntax_output_with_interfaces(
        &format!(
            "{prefix}
pub message(value: Problem[String] | Missing): String -> case value {{
    Problem {{ detail: text }} -> text; Missing -> \"missing\"
}}."
        ),
        &[provider, other],
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    for arm in [
        "OtherProblem { detail: text } -> 1",
        "Problem { detail: text } -> text",
    ] {
        let diagnostics = check_syntax_output_with_interfaces(
            &format!(
                "{prefix}
pub message(value: Problem[String] | Missing): Int -> case value {{
    {arm}; Missing -> 0
}}."
            ),
            &[provider, other],
        );
        assert!(
            !diagnostics.is_empty(),
            "wrong provider or field type accepted: {arm}"
        );
    }
}

#[test]
fn record_union_patterns_bind_declared_fields_and_cover_the_variant() {
    let diagnostics = check_syntax_output(
        r#"
module fixture.RecordUnion.
pub struct InvalidPage { field: String }.
pub type Unavailable.
pub type Failure = InvalidPage | Unavailable.
pub message(value: Failure): String -> case value {
    InvalidPage { field: field } -> field;
    Unavailable -> "unavailable"
}.
"#,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn record_union_patterns_cover_local_types_with_project_interfaces_loaded() {
    let source = r#"
module fixture.ProjectRecord.
pub struct InvalidPage { field: String }.
pub type Missing.
pub type Failure = InvalidPage | Missing.
pub message(value: Failure): String -> case value {
    InvalidPage { field: text } -> text; Missing -> "missing"
}.
"#;
    let diagnostics = check_syntax_output_with_interface(source, source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn record_union_patterns_preserve_generic_field_types() {
    let diagnostics = check_syntax_output(
        r#"
module fixture.GenericRecordUnion.
pub struct Value[T] { item: T }.
pub type Missing.
pub message(value: Value[String] | Missing): String -> case value {
    Value { item: item } -> item;
    Missing -> "missing"
}.
"#,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn record_union_patterns_reject_wrong_fields_and_partial_coverage() {
    for (arm, expected) in [
        ("InvalidPage { field: 1 } -> true", "pattern"),
        ("InvalidPage { unknown: field } -> true", "record pattern"),
        ("InvalidPage { field: \"page\" } -> true", "non-exhaustive"),
        (
            "InvalidPage { field: field } where false -> true",
            "non-exhaustive",
        ),
    ] {
        let diagnostics = check_syntax_output(&format!(
            r#"
module fixture.BadRecordUnion.
pub struct InvalidPage {{ field: String }}.
pub type Unavailable.
pub check(value: InvalidPage | Unavailable): Bool -> case value {{
    {arm}; Unavailable -> false
}}.
"#
        ));
        assert!(
            diagnostics.iter().any(|d| d.message.contains(expected)),
            "{arm}: {diagnostics:?}"
        );
    }
}

#[test]
fn record_union_patterns_resolve_local_struct_despite_unrelated_atom() {
    let source = r#"
module fixture.WriteRequests.
pub type Scalar.
pub struct Minimum { value: Int }.
pub type Rule = Scalar | Minimum.
pub struct Field { rule: Rule }.
pub direct(rule: Rule): Int -> case rule {
    Scalar -> 0;
    Minimum { value: bound } -> bound
}.
pub minimum(field: Field): Int -> case field.rule {
    Scalar -> 0;
    Minimum { value: bound } -> bound
}.
"#;
    let other = "module fixture.Inserts. pub type Minimum.";
    for interfaces in [[source, other], [other, source]] {
        let diagnostics = check_syntax_output_with_interfaces(source, &interfaces);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }
}
