use super::*;
use crate::terlan_syntax::parse_module_as_syntax_output;

#[test]
fn explicit_receiver_uses_the_implementation_target() {
    let source = parse_module_as_syntax_output(
        r#"
module intervals.
pub struct Interval { low: Int, high: Int }.
pub trait Validate[T] { (value: T) validate(): Bool. }.
pub impl Validate for Interval {
    (value: Interval) validate(): Bool -> value.low <= value.high.
}.
pub valid(item: Interval): Bool -> item.validate().
"#,
    )
    .unwrap();
    let normalized = normalize_trait_parameters(&source, &HashMap::new());
    let SyntaxDeclarationPayload::TraitImpl {
        trait_ref, methods, ..
    } = &normalized.declarations[2].payload
    else {
        panic!("implementation")
    };
    assert_eq!(trait_ref.text, "Validate[Interval]");
    assert_eq!(methods[0].params[0].annotation.text, "Interval");
    assert_eq!(
        normalized,
        normalize_trait_parameters(&normalized, &HashMap::new())
    );
    let resolved = resolve_syntax_module_output(&source).module;
    let errors = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn owner_position_comes_from_the_imported_receiver() {
    let provider = parse_module_as_syntax_output(
        r#"
module fixtures.Convert.
pub trait Convert[Output, Input] { (value: Input) convert(): Output. }.
"#,
    )
    .unwrap();
    let source = parse_module_as_syntax_output(
        r#"
module fixtures.Count.
import fixtures.Convert.{Convert}.
pub struct Count { count: Int }.
pub impl Convert[Int] for Count {
    (value: Count) convert(): Int -> value.count.
}.
"#,
    )
    .unwrap();
    let mut interfaces = HashMap::from([(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    )]);
    let normalized = normalize_trait_parameters(&source, &interfaces);
    let SyntaxDeclarationPayload::TraitImpl { trait_ref, .. } = &normalized.declarations[2].payload
    else {
        panic!("implementation")
    };
    assert_eq!(trait_ref.text, "Convert[Int, Count]");
    let resolved = resolve_syntax_module_output_with_interfaces(&source, &interfaces).module;
    let errors = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
    assert!(errors.is_empty(), "{errors:?}");
    interfaces.insert(
        source.module_name.clone(),
        syntax_module_output_to_interface(&source),
    );
    normalize_trait_parameter_interfaces(&mut interfaces);
    let conformance = &interfaces[&source.module_name].trait_conformances[0];
    assert!(
        conformance.trait_ref.ends_with("[Int, Count]"),
        "{conformance:?}"
    );
}

#[test]
fn unrelated_implementation_receiver_is_rejected() {
    let source = parse_module_as_syntax_output(
        r#"
module intervals.
pub struct Interval { low: Int }.
pub struct Other { low: Int }.
pub trait Validate[T] { (value: T) validate(): Bool. }.
pub impl Validate for Interval { (value: Other) validate(): Bool -> value.low > 0. }.
"#,
    )
    .unwrap();
    let resolved = resolve_syntax_module_output(&source).module;
    let errors = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("parameter 1")
                && error.message.contains("Interval")
                && error.message.contains("Other")),
        "{errors:?}"
    );
}

#[test]
fn methodless_and_conflicting_receivers_do_not_invent_an_owner() {
    let source=parse_module_as_syntax_output(r#"
module example.
pub trait Mark[T] { mark(value: T): Bool. }.
pub trait Relation[A, B] { (a: A) first(): Bool. (b: B) second(): Bool. }.
pub impl Mark for Int { mark(value: Int): Bool -> true. }.
pub impl Relation[String] for Int { (a: Int) first(): Bool -> true. (b: String) second(): Bool -> true. }.
"#).unwrap();
    assert_eq!(normalize_trait_parameters(&source, &HashMap::new()), source);
}

#[test]
fn authored_owner_arguments_are_rejected_at_the_trait_reference() {
    for repeated in ["Interval", "Other"] {
        let input = format!(
            r#"
module intervals.
pub struct Interval {{ low: Int }}.
pub struct Other {{ low: Int }}.
pub trait Validate[T] {{ (value: T) validate(): Bool. }}.
pub impl Validate[{repeated}] for Interval {{ (value: {repeated}) validate(): Bool -> value.low > 0. }}.
"#
        );
        let source = parse_module_as_syntax_output(&input).unwrap();
        let resolved = resolve_syntax_module_output(&source).module;
        let error = resolved
            .diagnostics
            .iter()
            .find(|d| d.message.contains("Validate for Interval"))
            .unwrap_or_else(|| panic!("{:?}", resolved.diagnostics));
        assert_eq!(
            &input[error.span.start..error.span.end],
            format!("Validate[{repeated}]")
        );
    }
}

#[test]
fn receiver_suggestion_preserves_the_conversion_destination() {
    let source = parse_module_as_syntax_output(
        r#"
module example.
pub trait Convert[Output, Input] { (value: Input) convert(): Output. }.
pub impl Convert[Int, String] for String { (value: String) convert(): Int -> 1. }.
"#,
    )
    .unwrap();
    let resolved = resolve_syntax_module_output(&source).module;
    assert!(
        resolved
            .diagnostics
            .iter()
            .any(|d| d.message.contains("Convert[Int] for String")),
        "{:?}",
        resolved.diagnostics
    );
}

#[test]
fn independent_type_constructor_remains_explicit() {
    let source = parse_module_as_syntax_output(
        r#"
module lift.
pub struct Box[T] { item: T }.
pub trait Lift[Value, F[_]] { (value: Value) lift(): F[Value]. }.
pub impl Lift[Box] for Int { (value: Int) lift(): Box[Int] -> Box { item: value }. }.
"#,
    )
    .unwrap();
    let normalized = normalize_trait_parameters(&source, &HashMap::new());
    let SyntaxDeclarationPayload::TraitImpl { trait_ref, .. } = &normalized.declarations[2].payload
    else {
        panic!("implementation")
    };
    assert_eq!(trait_ref.text, "Lift[Int, Box]");
    let resolved = resolve_syntax_module_output(&source).module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn constructor_receiver_uses_target_and_keeps_independent_parameter() {
    let source = parse_module_as_syntax_output(
        r#"
module pairs.
pub struct Pair[A, B] { left: A, right: B }.
pub trait Measure[Output, C[_, _]] { (value: C[A, B]) measure[A, B](): Output. }.
pub impl Measure[Int] for Pair { (value: Pair[A, B]) measure[A, B](): Int -> 1. }.
"#,
    )
    .unwrap();
    let normalized = normalize_trait_parameters(&source, &HashMap::new());
    let SyntaxDeclarationPayload::TraitImpl { trait_ref, .. } = &normalized.declarations[2].payload
    else {
        panic!("implementation")
    };
    assert_eq!(trait_ref.text, "Measure[Int, Pair]");
    let resolved = resolve_syntax_module_output(&source).module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn nested_parameter_does_not_identify_the_receiver() {
    let source = parse_module_as_syntax_output(
        r#"
module sample.
pub trait Size[T] { (items: List[T]) size(): Int. }.
pub impl Size[Int] for List[Int] { (items: List[Int]) size(): Int -> 0. }.
"#,
    )
    .unwrap();
    let result = resolve_syntax_module_output(&source).module;
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_eq!(source, normalize_trait_parameters(&source, &HashMap::new()));
}
#[test]
fn negative_conformance_retains_one_target() {
    let source = parse_module_as_syntax_output(
        r#"
module secured.
pub trait Show[T] { (item: T) show(): String. }.
pub opaque type Secret.
pub impl not Show[Secret].
"#,
    )
    .unwrap();
    assert_eq!(normalize_trait_parameters(&source, &HashMap::new()), source);
    let mut interfaces = HashMap::from([(
        source.module_name.clone(),
        syntax_module_output_to_interface(&source),
    )]);
    normalize_trait_parameter_interfaces(&mut interfaces);
    let rendered = interfaces[&source.module_name].to_terlan_interface_text();
    assert!(
        rendered.contains("pub impl not Show[Secret]."),
        "{rendered}"
    );
}

#[test]
fn structural_implication_supplies_evidence_on_the_target() {
    let source = parse_module_as_syntax_output(
        r#"
module titles.
pub trait Render[T] { (value: T) render(): String. }.
pub impl Render[T => {title: String}] for T {
    (value: T) render(): String -> value.title.
}.
"#,
    )
    .unwrap();
    let resolved = resolve_syntax_module_output(&source).module;
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let rendered = resolved.interface.to_terlan_interface_text();
    assert!(
        rendered.contains("Render[T => {title: String}] for T"),
        "{rendered}"
    );
}

#[test]
fn structural_implication_cannot_replace_a_different_target() {
    let source = parse_module_as_syntax_output(
        r#"
module titles.
pub struct Article { title: String }.
pub trait Render[T] { (value: T) render(): String. }.
pub impl Render[T => {title: String}] for Article {
    (value: T) render(): String -> value.title.
}.
"#,
    )
    .unwrap();
    let resolved = resolve_syntax_module_output(&source).module;
    assert!(!resolved.diagnostics.is_empty());
}

#[test]
fn bound_subject_fills_the_declared_receiver_slot() {
    let source = parse_module_as_syntax_output(
        r#"
module conversions.
pub trait Convert[Output, Input] { (value: Input) convert(): Output. }.
pub trait Check[T] { (value: T) check(): Bool. }.
pub integer[T: Convert[Int] + Check](value: T): Int -> value.convert().
"#,
    )
    .unwrap();
    let norm = normalize_trait_parameters(&source, &HashMap::new());
    let SyntaxDeclarationPayload::Function { generic_bounds, .. } = &norm.declarations[2].payload
    else {
        panic!("function")
    };
    assert_eq!(generic_bounds, &["T: Convert[Int, T] + Check"]);
    assert_eq!(norm, normalize_trait_parameters(&norm, &HashMap::new()));
    let resolved = resolve_syntax_module_output(&source).module;
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let errors = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn reject_repeated_and_mismatched_bound_subjects() {
    for args in ["T, Int", "Int, T"] {
        let program = format!(
            r#"
module conversions.
pub trait Convert[Input, Output] {{ (value: Input) convert(): Output. }}.
pub integer[T: Convert[{args}]](value: T): Int -> value.convert().
"#
        );
        let source = parse_module_as_syntax_output(&program).unwrap();
        let resolved = resolve_syntax_module_output(&source).module;
        assert!(
            resolved
                .diagnostics
                .iter()
                .any(|d| d.message.contains("takes its receiver from `T`")),
            "{:?}",
            resolved.diagnostics
        );
    }
}

#[test]
fn imported_bound_uses_the_receiver_position_of_the_selected_provider() {
    let mut interfaces = HashMap::new();
    for text in [
        "module first.Convert. pub trait Convert[A, B] { (input: A) convert(): B. }.",
        "module second.Convert. pub trait Convert[A, B] { (input: B) convert(): A. }.",
    ] {
        let provider = parse_module_as_syntax_output(text).unwrap();
        interfaces.insert(
            provider.module_name.clone(),
            syntax_module_output_to_interface(&provider),
        );
    }
    let source = parse_module_as_syntax_output(
        r#"
module app.Forward.
import first.Convert.{Convert as From}.
import second.Convert.{Convert as To}.
pub left[T: From[Int]](value: T): Int -> value.convert().
pub right[T: To[Int]](value: T): Int -> value.convert().
"#,
    )
    .unwrap();
    let normalized = normalize_trait_parameters(&source, &interfaces);
    for (index, expected) in [(2, "T: From[T, Int]"), (3, "T: To[Int, T]")] {
        let SyntaxDeclarationPayload::Function { generic_bounds, .. } =
            &normalized.declarations[index].payload
        else {
            panic!("function");
        };
        assert_eq!(generic_bounds, &[expected]);
    }
    let resolved = resolve_syntax_module_output_with_interfaces(&source, &interfaces).module;
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let errors = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn public_receiver_errors_survive_provider_interface_normalization() {
    let api = parse_module_as_syntax_output(
        r#"
module api.Backend.
pub trait Backend[Owner, State, Failure] {
    (backend: Owner) perform(input: State): Failure.
}.
"#,
    )
    .unwrap();
    for (arguments, expected) in [
        ("Int, String", None),
        ("Int", Some("expects 2 explicit type argument(s), found 1")),
        (
            "Simple, Int, String",
            Some("use `Backend[Int, String] for Simple`"),
        ),
    ] {
        let text = format!(
            r#"
module provider.Simple.
import api.Backend.{{Backend}}.
pub struct Simple {{ offset: Int }}.
pub impl Backend[{arguments}] for Simple {{
    (backend: Simple) perform(input: Int): String -> "done".
}}.
"#
        );
        let provider = parse_module_as_syntax_output(&text).unwrap();
        let diagnostics = dependency_receiver_diagnostics([&api, &provider].into_iter());
        if let Some(message) = expected {
            assert_eq!(diagnostics.len(), 1);
            let (index, diagnostic) = &diagnostics[0];
            assert_eq!(*index, 1);
            assert!(
                diagnostic.message.contains(message),
                "{}",
                diagnostic.message
            );
            assert!(text[diagnostic.span.start..diagnostic.span.end].starts_with("Backend"));
        } else {
            assert!(diagnostics.is_empty());
        }
    }
}

#[test]
fn invalid_receiver_arity_uses_only_source_argument_counts() {
    let source = parse_module_as_syntax_output(
        r#"
module probe.Check.
pub trait Backend[Owner, State, Failure] {
    (backend: Owner) perform(input: State): Failure.
}.
pub struct Simple { offset: Int }.
pub impl Backend[Int] for Simple {
    (backend: Simple) perform(input: Int): String -> "done".
}.
"#,
    )
    .unwrap();
    let mut resolved = resolve_syntax_module_output(&source).module;
    let errors = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0]
        .message
        .contains("expects 2 explicit type argument(s), found 1"));
    let emitted = std::mem::take(&mut resolved.diagnostics);
    assert_eq!(emitted.len(), 1);
    let remaining = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
    assert!(remaining.is_empty(), "{remaining:?}");
}

#[test]
fn module_qualified_implementations_select_the_declared_owner_slot() {
    let provider = parse_module_as_syntax_output(
        "module services.Codec. pub trait Convert[Output, Source] { (source: Source) convert(): Output. }.",
    ).unwrap();
    let interfaces = HashMap::from([(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    )]);
    for (import, name) in [
        ("import services.Codec.", "Codec.Convert"),
        ("import services.{Codec}.", "Codec.Convert"),
        ("import services.{Codec as Wire}.", "Wire.Convert"),
        ("import services.Codec.", "services.Codec.Convert"),
    ] {
        let source = parse_module_as_syntax_output(&format!(
            r#"
module app.Sample.
{import}
pub struct Item {{ id: Int }}.
pub impl {name}[Int] for Item {{
    (source: Item) convert(): Int -> source.id.
}}.
"#
        ))
        .unwrap();
        let normalized = normalize_trait_parameters(&source, &interfaces);
        let SyntaxDeclarationPayload::TraitImpl { trait_ref, .. } =
            &normalized.declarations[2].payload
        else {
            panic!("impl")
        };
        assert_eq!(
            trait_ref.text, "services.Codec.Convert[Int, Item]",
            "{import}"
        );
        let resolved = resolve_syntax_module_output_with_interfaces(&source, &interfaces).module;
        let errors = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
        assert!(errors.is_empty(), "{name}: {errors:?}");
    }
}
