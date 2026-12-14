use super::*;

const OUTPUT: &str = "pub type Mode: Int = OFF = 1 | ON = 2.";

#[test]
fn local_and_imported_valued_results_use_the_same_branch_rules() {
    let provider =
        parse_module_as_syntax_output(&format!("module device.Mode.\n{OUTPUT}")).unwrap();
    for (declaration, interfaces) in [
        (OUTPUT, HashMap::new()),
        (
            "import device.Mode.{Mode}.",
            HashMap::from([(
                provider.module_name.clone(),
                syntax_module_output_to_interface(&provider),
            )]),
        ),
    ] {
        let source = format!(
            r#"
module device.Switch.
{declaration}
pub type Signal: Int = STOP = 1 | START = 2.
pub select(signal: Signal): Mode ->
    case signal {{
        Signal.STOP -> Mode.OFF;
        Signal.START -> Mode.ON
    }}.
pub enable(enabled: Bool): Mode ->
    if {{ enabled -> Mode.ON; _ -> Mode.OFF }}.
"#
        );
        let syntax = parse_module_as_syntax_output(&source).unwrap();
        let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
        let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let (prepared, diagnostics) =
            super::super::prepare_syntax_constants_with_interfaces(&syntax, &interfaces);
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let resolved = resolve_syntax_module_output_with_interfaces(&prepared, &interfaces).module;
        let diagnostics = type_check_syntax_module_output(&prepared, &resolved);
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    }
}

#[test]
fn nested_valued_results_check_the_leaf_owner_and_representation() {
    for result in ["Mode.ON", "mode", "Mode.parse(2)", "2", "Signal.START"] {
        let source = format!(
            r#"
module device.Switch.
{OUTPUT}
pub type Signal: Int = STOP = 1 | START = 2.
pub select(signal: Signal, mode: Mode, enabled: Bool): Mode ->
    case signal {{
        Signal.STOP -> Mode.OFF;
        Signal.START -> if {{ enabled -> {result}; _ -> Mode.OFF }}
    }}.
"#
        );
        let syntax = parse_module_as_syntax_output(&source).unwrap();
        let (_, diagnostics) = prepare_syntax_constants(&syntax);
        if matches!(result, "2" | "Signal.START") {
            assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
            let diagnostic = &diagnostics[0];
            assert!(
                diagnostic
                    .message
                    .contains("IMPLICIT_VALUED_UNION_CONVERSION"),
                "{diagnostics:#?}"
            );
            assert_eq!(&source[diagnostic.span.start..diagnostic.span.end], result);
        } else {
            assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        }
    }
}

#[test]
fn raw_arguments_inside_a_branch_cannot_bypass_valued_checks() {
    let source = format!(
        r#"
module device.Switch.
{OUTPUT}
read(mode: Mode): Bool -> true.
pub enabled(flag: Bool): Bool -> if {{ flag -> read(2); _ -> false }}.
"#
    );
    let syntax = parse_module_as_syntax_output(&source).unwrap();
    let (_, diagnostics) = prepare_syntax_constants(&syntax);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
    assert!(diagnostics[0]
        .message
        .contains("IMPLICIT_VALUED_UNION_CONVERSION"));
}
