use super::*;

const OPTION: &str = include_str!("../../../../../../std/core/Option.terl");

#[test]
fn forwarded_bound_supplies_nested_output_without_equating_key_and_value() {
    let source = r#"
module example.Batches.
import std.core.Option.Option.
pub trait Batch[P, Key, Output] {
    (provider: P) load(keys: List[Key]): List[Output].
}.
pub fetch[P, Key, Output](keys: List[Key], provider: Batch[P, Key, Output]): List[Output] ->
    provider.load(keys).
pub forward[P, Key, Value](keys: List[Key], provider: Batch[P, Key, Option[Value]]): List[Option[Value]] ->
    fetch(keys, provider).
"#;
    let diagnostics = check_syntax_output_with_interface(source, OPTION);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    for wrong in ["Option[Key]", "Option[Int]", "Value"] {
        let invalid = source.replace("List[Option[Value]] ->", &format!("List[{wrong}] ->"));
        let diagnostics = check_syntax_output_with_interface(&invalid, OPTION);
        assert!(!diagnostics.is_empty(), "accepted {wrong}");
    }
}

const INTEGERS: &str = r#"
impl Route[Option[Int]] for Router {
    (receiver: Router) route(value: Option[Int]): Int -> 1.
}.
"#;
const STRINGS: &str = r#"
impl Route[Option[String]] for Router {
    (receiver: Router) route(value: Option[String]): Int -> 2.
}.
"#;

fn check(implementations: &str, call: &str) -> Vec<Diagnostic> {
    let source = format!(
        r#"
module example.Routing.
import std.core.Option.{{None, Option, Some}}.
struct Router {{}}.
trait Route[R, Input] {{
    (receiver: R) route(value: Input): Int.
}}.
{implementations}
(receiver: Router) forward[R: Route[Input], Input](destination: R, value: Input): Int ->
    destination.route(value).
pub run(router: Router): Int -> router.{call}.
"#
    );
    check_syntax_output_with_interfaces(&source, &[OPTION])
}

#[test]
fn unique_union_contract_checks_payload_and_respects_explicit_types() {
    for call in ["forward(router, Some(1))", "forward(router, None)"] {
        let errors = check(INTEGERS, call);
        assert!(errors.is_empty(), "{call}: {errors:#?}");
    }
    for call in [
        r#"forward(router, Some("wrong"))"#,
        "forward[Router, Option[String]](router, None)",
    ] {
        let errors = check(INTEGERS, call);
        assert!(
            errors.iter().any(|d| d.message.contains("forward")),
            "{call}: {errors:#?}"
        );
    }
}

#[test]
fn ambiguous_absence_requires_more_evidence_in_either_order() {
    for implementations in [[INTEGERS, STRINGS], [STRINGS, INTEGERS]] {
        let implementations = implementations.concat();
        for call in [
            "forward(router, Some(1))",
            r#"forward(router, Some("one"))"#,
            "forward[Router, Option[Int]](router, None)",
        ] {
            let errors = check(&implementations, call);
            assert!(errors.is_empty(), "{call}: {errors:#?}");
        }
        let errors = check(&implementations, "forward(router, None)");
        assert!(
            errors.iter().any(|d| d.message.contains("forward")),
            "{errors:#?}"
        );
    }
}

const VALIDATE: &str = r#"
module example.Validate.
pub trait Validate[T] {
    (value: T) validate(): Bool.
}.
"#;

const CHOICE: &str = r#"
module example.Choice.
import example.Validate.
pub type A.
pub type B.
pub type Choice = {A, Int} | {B, Int, Int}.
pub impl Validate for Choice {
    (value: Choice) validate(): Bool -> true.
}.
pub check(value: Choice): Bool -> value.validate().
"#;

#[test]
fn selected_alias_and_implicit_receiver_share_the_same_provider() {
    let consumer = r#"
module example.Review.
import example.Validate.{Validate as Check}.
import example.Choice.{Choice}.
pub accepted[T: Check](value: T): Bool -> value.validate().
pub check(value: Choice): Bool -> accepted(value) and value.validate().
"#;
    for interfaces in [[VALIDATE, CHOICE], [CHOICE, VALIDATE]] {
        let errors = check_syntax_output_with_interfaces(consumer, &interfaces);
        assert!(errors.is_empty(), "{errors:#?}");
    }
}

#[test]
fn public_union_receiver_is_unique_with_its_own_interface() {
    for interfaces in [
        vec![VALIDATE],
        vec![VALIDATE, CHOICE],
        vec![CHOICE, VALIDATE],
    ] {
        let errors = check_syntax_output_with_interfaces(CHOICE, &interfaces);
        assert!(errors.is_empty(), "{errors:#?}");
    }
}

#[test]
fn local_receiver_trait_is_unique_with_its_own_interface() {
    let local = CHOICE.replace(
        "import example.Validate.",
        "pub trait Validate[T] { (value: T) validate(): Bool. }.",
    );
    for interfaces in [vec![], vec![local.as_str()]] {
        let errors = check_syntax_output_with_interfaces(&local, &interfaces);
        assert!(errors.is_empty(), "{errors:#?}");
    }
    let consumer = r#"
module example.Consumer.
import example.Choice.{Choice}.
pub check(value: Choice): Bool -> value.validate().
"#;
    let errors = check_syntax_output_with_interfaces(consumer, &[&local]);
    assert!(errors.is_empty(), "{errors:#?}");
}

#[test]
fn other_union_receiver_providers_still_participate_in_dispatch() {
    let consumer = r#"
module example.Consumer.
import example.Choice.{Choice}.
import example.Validate.
pub check(value: Choice): Bool -> value.validate().
"#;
    let errors = check_syntax_output_with_interfaces(consumer, &[VALIDATE, CHOICE]);
    assert!(errors.is_empty(), "{errors:#?}");

    let other = r#"
module example.Second.
pub trait Second[T] {
    (value: T) validate(): Bool.
}.
"#;
    let both = CHOICE.replace(
        "import example.Validate.",
        "import example.Validate.\nimport example.Second.",
    ) + r#"
pub impl Second for Choice {
    (value: Choice) validate(): Bool -> false.
}.
"#;
    let errors = check_syntax_output_with_interfaces(&both, &[VALIDATE, other]);
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("ambiguous trait receiver method")),
        "distinct implementations must not collapse: {errors:#?}"
    );
}
