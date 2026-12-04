use super::{format_source_module, parse_module_as_syntax_output, SyntaxDeclarationPayload};

const SOURCE: &str = r#"module docs.Unions.

/** Closed status alternatives. */
pub type Status =
    /** The operation can proceed. */
    Ready
    /** The operation cannot proceed. */
    | Failed.

/** Stable response codes. */
pub type Response: Int =
    /** The request succeeded. */
    OK = 200
    /** The requested value is absent. */
    | NOT_FOUND = 404.
"#;

/// Union-alternative docs survive syntax output and canonical formatting.
#[test]
fn union_alternative_docs_survive_syntax_and_formatting() {
    let parsed = parse_module_as_syntax_output(SOURCE).expect("parse documented unions");
    let types = parsed
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Type {
                name,
                variants,
                valued_arms,
                ..
            } => Some((name.as_str(), variants, valued_arms)),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(types[0].0, "Status");
    assert_eq!(types[0].1[0].docs, ["The operation can proceed."]);
    assert_eq!(types[0].1[1].docs, ["The operation cannot proceed."]);
    assert_eq!(types[1].0, "Response");
    assert_eq!(types[1].2[0].docs, ["The request succeeded."]);
    assert_eq!(types[1].2[1].docs, ["The requested value is absent."]);

    let formatted = format_source_module(SOURCE).expect("format documented unions");
    assert!(formatted.contains("The operation can proceed."));
    assert!(formatted.contains("The requested value is absent."));
    let reparsed = parse_module_as_syntax_output(&formatted).expect("reparse formatted unions");
    let reparsed_types = reparsed
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Type {
                variants,
                valued_arms,
                ..
            } => Some((variants, valued_arms)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(reparsed_types[0].0[1].docs, types[0].1[1].docs);
    assert_eq!(reparsed_types[1].1[1].docs, types[1].2[1].docs);
}
