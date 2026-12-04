use super::{parse_interface_module_as_syntax_output, syntax_module_output_to_interface};

const SOURCE: &str = r#"module docs.Interface.

/** Closed states. */
pub type State =
    /** Work is ready. */
    Ready
    /** Work has failed. */
    | Failed.

/** Stable response codes. */
pub type Response: Int =
    /** The request succeeded. */
    OK = 200
    /** The requested value is absent. */
    | NOT_FOUND = 404.
"#;

/// Full interfaces retain alternative docs while type summaries remain lean.
#[test]
fn interface_round_trip_preserves_union_alternative_docs() {
    let syntax = parse_interface_module_as_syntax_output(SOURCE).expect("parse interface");
    let interface = syntax_module_output_to_interface(&syntax);

    assert_eq!(interface.type_variant_docs["State"][0], ["Work is ready."]);
    assert_eq!(
        interface.valued_unions["Response"].arms[1].docs,
        ["The requested value is absent."]
    );

    let rendered = interface.to_terlan_interface_text();
    assert!(rendered.contains("/// Work is ready."));
    assert!(rendered.contains("/// The requested value is absent."));
    let reparsed =
        parse_interface_module_as_syntax_output(&rendered).expect("reparse documented interface");
    let round_trip = syntax_module_output_to_interface(&reparsed);
    assert_eq!(round_trip.type_variant_docs, interface.type_variant_docs);
    assert_eq!(
        round_trip.valued_unions["Response"].arms[1].docs,
        interface.valued_unions["Response"].arms[1].docs
    );

    let type_summary = interface.to_terlan_interface_type_text();
    assert!(!type_summary.contains("Work is ready."));
    assert!(!type_summary.contains("requested value is absent"));
    let doc_summary = interface.to_terlan_interface_doc_text();
    assert!(doc_summary.contains("Work is ready."));
    assert!(doc_summary.contains("The requested value is absent."));
}
