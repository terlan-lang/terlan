//! Fixed expectations captured and cross-checked before the old parser was removed.
use super::{lalrpop_boundary as boundary, lalrpop_lowering, parser};

#[derive(serde::Deserialize)]
struct Fixture {
    mode: String,
    source: String,
    expected: String,
}

#[test]
fn production_parser_preserves_captured_ast_errors_and_lexical_protocol() {
    let fixtures: Vec<Fixture> =
        serde_json::from_str(include_str!("fixtures/parser_regressions.json")).unwrap();
    assert!(
        fixtures.len() >= 750,
        "parser regression inventory unexpectedly small"
    );
    for fixture in fixtures {
        let source = fixture.source.as_str();
        let actual = match fixture.mode.as_str() {
            "module" => format!(
                "{:?}",
                parser::parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"))
            ),
            "interface" => {
                // Captured before the interface facade erases implicit atom
                // variants from declarations whose public body is omitted.
                let syntax = boundary::parse_lalrpop_interface_syntax(source).unwrap();
                format!(
                    "{:?}",
                    lalrpop_lowering::lower_lalrpop_interface_module(
                        source,
                        &syntax,
                        &super::lexer::lex(source).unwrap()
                    )
                    .unwrap()
                )
            }
            "module_error" => {
                let error = parser::parse_module(source).unwrap_err();
                format!("{:?}", (error.message, error.span))
            }
            "syntax_rejection" => {
                assert!(
                    boundary::parse_lalrpop_module_syntax(source).is_err(),
                    "{source}"
                );
                String::new()
            }
            "script" => format!(
                "{:?}",
                parser::parse_script(source, "script.Validation").unwrap()
            ),
            "script_format" => format!(
                "{:?}",
                parser::parse_script_for_format(source, "script.Validation").unwrap()
            ),
            "script_body" => {
                let tree = terlan_source_parser::parse_script_body(source).unwrap();
                let node = terlan_syntax_lowering::lower_script_body(source, &tree).unwrap();
                format!(
                    "{:?}",
                    lalrpop_lowering::lower_lalrpop_expression(source, &node).unwrap()
                )
            }
            "header" => format!("{:?}", boundary::parse_lalrpop_module_header(source)),
            "tokens" => format!(
                "{:?}",
                boundary::parse_lalrpop_token_output(source)
                    .map(|output| output.tokens)
                    .map_err(|error| (error.message, error.span))
            ),
            mode => panic!("unknown fixture mode {mode}"),
        };
        if actual != fixture.expected {
            let index = actual
                .chars()
                .zip(fixture.expected.chars())
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| actual.chars().count().min(fixture.expected.chars().count()));
            let snippet = |text: &str| {
                text.chars()
                    .skip(index.saturating_sub(100))
                    .take(300)
                    .collect::<String>()
            };
            panic!(
                "{}: {source}\noutput differs at character {index}\nactual: {}\nexpected: {}",
                fixture.mode,
                snippet(&actual),
                snippet(&fixture.expected)
            );
        }
    }
}
