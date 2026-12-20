//! Declaration-site owners must obey the same contract as explicit impls.

use super::*;
use crate::terlan_syntax::parse_module_as_syntax_output;

#[test]
fn providers_check_declared_owners_before_interface_expansion() {
    let contract = parse_module_as_syntax_output(
        "module api.Reader. pub trait Read[Output, Owner] { (value: Owner) read(): Output. }.",
    )
    .unwrap();
    let interfaces = HashMap::from([(
        contract.module_name.clone(),
        syntax_module_output_to_interface(&contract),
    )]);
    for (application, diagnostic) in [
        ("Read[Int]", None),
        ("Read", Some("expects 1 explicit type argument(s), found 0")),
        ("Read[Int, Box[T]]", Some("use `implements Read[Int]`")),
        ("Read[Int, Other]", Some("use `implements Read[Int]`")),
    ] {
        let source = format!(
            "module provider.Box. import api.Reader.{{Read}}. pub struct Box[T] implements {application} {{ value: T }}."
        );
        let provider = parse_module_as_syntax_output(&source).unwrap();
        let errors = dependency_receiver_diagnostics([&contract, &provider].into_iter());
        let resolved = resolve_syntax_module_output_with_interfaces(&provider, &interfaces).module;
        if let Some(expected) = diagnostic {
            let [(1, error)] = errors.as_slice() else {
                panic!("{errors:?}")
            };
            assert!(error.message.contains(expected), "{error:?}");
            assert!(source[error.span.start..error.span.end].starts_with("Read"));
            assert!(
                resolved
                    .diagnostics
                    .iter()
                    .any(|d| d.message == error.message),
                "{:?}",
                resolved.diagnostics
            );
        } else {
            assert!(errors.is_empty(), "{errors:?}");
            assert!(
                resolved.diagnostics.is_empty(),
                "{:?}",
                resolved.diagnostics
            );
            let normalized = normalize_trait_parameters(&provider, &interfaces);
            assert_eq!(
                normalized,
                normalize_trait_parameters(&normalized, &interfaces)
            );
            let SyntaxDeclarationPayload::Struct { implements, .. } =
                &normalized.declarations[1].payload
            else {
                panic!("struct")
            };
            assert_eq!(implements[0].text, "Read[Int, Box[T]]");
        }
    }
}

#[test]
fn aliases_and_structs_share_receiver_inference_without_changing_marker_arguments() {
    let source = parse_module_as_syntax_output(
        r#"
module example.Choice.
pub trait Measure[T] { (value: T) measure(): Int. }.
pub trait Marker[T] {}.
pub type Choice implements Measure, Marker[Choice] = Int | String.
"#,
    )
    .unwrap();
    let normalized = normalize_trait_parameters(&source, &HashMap::new());
    let SyntaxDeclarationPayload::Type { implements, .. } = &normalized.declarations[2].payload
    else {
        panic!("type")
    };
    assert_eq!(implements[0].text, "Measure[Choice]");
    assert_eq!(implements[1].text, "Marker[Choice]");
}
