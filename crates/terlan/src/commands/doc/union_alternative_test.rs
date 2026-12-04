use std::fs;
use std::process::ExitCode;

use super::{
    render_syntax_module_docs_html, render_syntax_module_docs_json,
    render_syntax_module_docs_markdown, run, validate_syntax_missing_docs,
};
use crate::{CliCommand, CliState};

const DOCUMENTED_SOURCE: &str = r#"module docs.Unions.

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

/// Every public docs format exposes union-alternative documentation.
#[test]
fn renders_union_alternative_documentation() {
    let module = crate::terlan_syntax::parse_module_as_syntax_output(DOCUMENTED_SOURCE)
        .expect("parse documented unions");

    let json = render_syntax_module_docs_json(&module);
    let value: serde_json::Value = serde_json::from_str(&json).expect("parse docs JSON");
    assert_eq!(
        value["declarations"][0]["alternatives"][0]["docs"][0],
        "Work is ready."
    );
    assert_eq!(
        value["declarations"][1]["alternatives"][1]["docs"][0],
        "The requested value is absent."
    );

    let markdown = render_syntax_module_docs_markdown(&module);
    assert!(markdown.contains("#### Alternatives"));
    assert!(markdown.contains("`Ready`: Work is ready."));
    assert!(markdown.contains("`NOT_FOUND`: The requested value is absent."));

    let html = render_syntax_module_docs_html(&module);
    assert!(html.contains("Alternatives"));
    assert!(html.contains("Work&#32;is&#32;ready."));
    assert!(html.contains("The&#32;requested&#32;value&#32;is&#32;absent."));
}

/// Missing-doc validation rejects undocumented alternatives of public unions.
#[test]
fn rejects_undocumented_public_union_alternatives() {
    let constant_union = crate::terlan_syntax::parse_module_as_syntax_output(
        r#"module docs.MissingConstant.
/** Closed states. */
pub type State = Ready | /** Failure state. */ Failed.
"#,
    )
    .expect("parse constant union");
    let error = validate_syntax_missing_docs(&constant_union)
        .expect_err("undocumented constant alternative must fail");
    assert!(error.message.contains("State.Ready"));

    let valued_union = crate::terlan_syntax::parse_module_as_syntax_output(
        r#"module docs.MissingValued.
/** Stable response codes. */
pub type Response: Int = OK = 200 | /** Missing value. */ NOT_FOUND = 404.
"#,
    )
    .expect("parse valued union");
    let error = validate_syntax_missing_docs(&valued_union)
        .expect_err("undocumented valued alternative must fail");
    assert!(error.message.contains("Response.OK"));
}

/// The public CLI enforces alternative docs while private unions remain local.
#[test]
fn missing_docs_cli_enforces_only_public_union_alternatives() {
    let root = crate::support::test_fs::temp_dir("doc", "union_alternatives");
    let source = root.join("Unions.terl");
    fs::write(
        &source,
        r#"module docs.Cli.
/** Public states. */
pub type PublicState = Ready | /** Failed state. */ Failed.
type PrivateState = Hidden | Internal.
"#,
    )
    .expect("write missing-doc fixture");

    let exit = run(
        CliCommand {
            verb: Some("doc".to_string()),
            args: vec![
                source.to_string_lossy().to_string(),
                "--check".to_string(),
                "--missing-docs".to_string(),
            ],
        },
        CliState::default(),
    );
    assert_eq!(exit, ExitCode::from(1));

    fs::write(&source, DOCUMENTED_SOURCE).expect("write documented fixture");
    let exit = run(
        CliCommand {
            verb: Some("doc".to_string()),
            args: vec![
                source.to_string_lossy().to_string(),
                "--check".to_string(),
                "--missing-docs".to_string(),
            ],
        },
        CliState::default(),
    );
    assert_eq!(exit, ExitCode::SUCCESS);
    fs::remove_dir_all(root).expect("remove doc fixture");
}
