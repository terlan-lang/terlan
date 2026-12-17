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

#[test]
fn valued_results_follow_bindings_and_failure_clauses() {
    for body in [
        "let days = count; if { days <= 0 -> Mode.OFF; _ -> Mode.ON }",
        "let days = count; Mode.ON",
        "let choice = Mode.ON; choice",
        "let choice = if { count > 0 -> Mode.ON; _ -> Mode.OFF }; choice",
        "when { true <- count > 0 } else { _ -> Mode.OFF }; Mode.ON",
    ] {
        let source =
            format!("module device.Switch.\n{OUTPUT}\npub select(count: Int): Mode -> {body}.");
        let syntax = parse_module_as_syntax_output(&source).unwrap();
        let (prepared, diagnostics) = prepare_syntax_constants(&syntax);
        assert!(diagnostics.is_empty(), "{body}: {diagnostics:#?}");
        let resolved =
            resolve_syntax_module_output_with_interfaces(&prepared, &HashMap::new()).module;
        let diagnostics = type_check_syntax_module_output(&prepared, &resolved);
        assert!(diagnostics.is_empty(), "{body}: {diagnostics:#?}");
    }
}

#[test]
fn valued_binding_results_reject_raw_or_shadowed_alternatives() {
    for body in [
        "let days = 2; if { days <= 0 -> Mode.OFF; _ -> 1 }",
        "let mode = 1; mode",
        "let days = 2; Signal.START",
        "when { true <- flag } else { _ -> 1 }; Mode.ON",
        "when { true <- flag } else { _ -> Mode.OFF }; 1",
    ] {
        let source = format!(
            "module device.Switch.\n{OUTPUT}\npub type Signal: Int = START = 1.\npub select(mode: Mode, flag: Bool): Mode -> {body}."
        );
        let syntax = parse_module_as_syntax_output(&source).unwrap();
        let (_, diagnostics) = prepare_syntax_constants(&syntax);
        assert_eq!(diagnostics.len(), 1, "{body}: {diagnostics:#?}");
        assert!(
            diagnostics[0]
                .message
                .contains("IMPLICIT_VALUED_UNION_CONVERSION"),
            "{body}: {diagnostics:#?}"
        );
    }
}

#[test]
fn local_union_tracks_record_and_option_through_nested_patterns() {
    let source = r#"
module device.Switch.
import std.collections.List.{List}.
import std.core.Option.{Option, Some, None}.
pub type Mode: Int = OFF = 1 | ON = 2.
pub struct Row { initial: Mode, }.
modes(): List[Mode] -> [Mode.OFF, Mode.ON].
read(mode: Mode): Bool -> mode == Mode.ON.
next(row: Row): Option[Mode] -> Some(row.initial).
pub check(book: List[{Row, List[Int]}], signals: List[Int]): Bool ->
    case {book, signals} {
        {[{row, prices} | _], [_ | _]} ->
            when { Some(mode) <- next(row) } else { None -> false };
            read(row.initial) and read(mode);
        _ -> false
    }.
pub check_capture(value: Option[Mode]): Bool ->
    case value { Some(mode) -> read(mode); None -> false }.
"#;
    let syntax = parse_module_as_syntax_output(source).unwrap();
    let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&syntax);
    let (prepared, diagnostics) = prepare_syntax_constants(&syntax);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let resolved = resolve_syntax_module_output_with_interfaces(&prepared, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&prepared, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
}

#[test]
fn raw_and_shadowed_captures_cannot_supply_a_local_union() {
    for expression in [
        "read(row.raw)",
        "case value { Some(mode) -> read(mode); None -> false }",
        "when { Some(mode) <- value } else { None -> false }; read(mode)",
        "let mode = 1; read(mode)",
        "read(row.other)",
    ] {
        let source = format!(
            r#"
module device.Switch.
import std.core.Option.{{Option, Some, None}}.
{OUTPUT}
pub type Other: Int = OTHER = 1.
pub struct Row {{raw: Int, other: Other,}}.
read(mode: Mode): Bool -> true.
pub check(mode: Mode, row: Row, value: Option[Int]): Bool -> {expression}.
"#
        );
        let syntax = parse_module_as_syntax_output(&source).unwrap();
        let (_, diagnostics) = prepare_syntax_constants(&syntax);
        assert_eq!(diagnostics.len(), 1, "{expression}: {diagnostics:#?}");
        assert!(diagnostics[0]
            .message
            .contains("IMPLICIT_VALUED_UNION_CONVERSION"));
    }
}

#[test]
fn invalid_argument_does_not_hide_valid_arms_or_independent_errors() {
    let source = format!(
        r#"
module device.Switch.
{OUTPUT}
read(mode: Mode): Bool -> mode == Mode.ON.
pub enabled(): Bool -> read(2) and read(Mode.OFF).
pub unrelated(): Int -> missing_value.
"#
    );
    let syntax = parse_module_as_syntax_output(&source).unwrap();
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &HashMap::new()).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    for expected in ["IMPLICIT_VALUED_UNION_CONVERSION", "missing_value"] {
        assert!(
            diagnostics.iter().any(|d| d.message.contains(expected)),
            "{diagnostics:#?}"
        );
    }
    for spurious in [
        "unknown value `Mode`",
        "field access requires struct receiver",
    ] {
        assert!(
            !diagnostics.iter().any(|d| d.message.contains(spurious)),
            "{diagnostics:#?}"
        );
    }
}

#[test]
fn forwarding_constructor_failures_preserves_only_the_declared_union() {
    for (constructor, reason, accepted) in [
        ("Level", "reason", true),
        ("CheckedLevel", "reason", true),
        ("CheckedLevel", "1", false),
        ("CheckedLevel", "Other.BAD", false),
    ] {
        let source = format!(
            r#"
module device.Levels.
import std.core.Result.{{Result, Ok, Err}}.
pub type Failure: Int = BAD = 1.
pub type Other: Int = BAD = 1.
pub opaque type Level = Int.
pub constructor {constructor} {{
    (x: Int): Result[Level, Failure] ->
        if {{ x < 0 -> Err(Failure.BAD); _ -> Ok(Level(x)) }}
}}.
pub load(x: Int): Result[Int, Failure] ->
    case {constructor}(x) {{
        Err(reason) -> Err({reason});
        Ok(_level) -> Ok(x)
    }}.
"#
        );
        let syntax = parse_module_as_syntax_output(&source).unwrap();
        let (_, diagnostics) = prepare_syntax_constants(&syntax);
        if accepted {
            assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
        } else {
            assert_eq!(diagnostics.len(), 1, "{source}: {diagnostics:?}");
            assert!(diagnostics[0]
                .message
                .contains("IMPLICIT_VALUED_UNION_CONVERSION"));
        }
    }
}

/// Constant folding must not confuse a value of the union with its backing integer.
#[test]
fn opaque_owner_projects_valued_unions_through_bindings_and_calls() {
    let source = r#"
module device.Switch.
pub type Mode: Int = OFF = 1 | ON = 2.
pub opaque type Setting = Mode.
pub opaque type Saved = Setting.
pub create(): Setting -> Setting(Mode.ON).
pub cutoff(value: Setting): Mode -> value.
pub direct(): Mode -> Setting(Mode.ON).
pub choose(value: Saved, flag: Bool): Mode ->
    let current = if { flag -> value; _ -> create() };
    current.
"#;
    let syntax = parse_module_as_syntax_output(source).unwrap();
    let (prepared, diagnostics) = prepare_syntax_constants(&syntax);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    for module in [&syntax, &prepared] {
        let resolved = resolve_syntax_module_output(module).module;
        let diagnostics = type_check_syntax_module_output(module, &resolved);
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    }
}

#[test]
fn opaque_owner_rejects_other_unions_and_unchecked_scalars() {
    for value in ["number", "raw", "other", "Other.ON", "2"] {
        let source = format!(
            r#"
module device.Switch.
{OUTPUT}
pub type Other: Int = OFF = 1 | ON = 2.
pub opaque type Raw = Int.
pub opaque type Different = Other.
pub invalid(number: Int, raw: Raw, other: Different): Mode ->
    if {{ number == 0 -> Mode.ON; _ -> {value} }}.
"#
        );
        let syntax = parse_module_as_syntax_output(&source).unwrap();
        let (_, diagnostics) = prepare_syntax_constants(&syntax);
        assert_eq!(diagnostics.len(), 1, "{source}: {diagnostics:#?}");
        assert!(diagnostics[0]
            .message
            .contains("IMPLICIT_VALUED_UNION_CONVERSION"));
        assert_eq!(
            &source[diagnostics[0].span.start..diagnostics[0].span.end],
            value
        );
    }
}

#[test]
fn opaque_owner_projection_is_private_and_requires_a_checked_arm() {
    let provider = parse_module_as_syntax_output(&format!(
        "module device.Switch. {OUTPUT} pub opaque type Setting = Mode."
    ))
    .unwrap();
    let interfaces = HashMap::from([(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    )]);
    for source in [
        format!("module device.Switch. {OUTPUT} pub opaque type Setting = Mode. pub invalid(): Setting -> Setting(2)."),
        "module device.User. import device.Switch.{Mode, Setting}. pub invalid(value: Setting): Mode -> value.".to_owned(),
        "module device.User. import device.Switch.{Mode, Setting}. pub invalid(value: Mode): Setting -> value.".to_owned(),
    ] {
        let syntax = parse_module_as_syntax_output(&source).unwrap();
        let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
        let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
        assert!(diagnostics.iter().any(|d| d.message.contains("Mode") && d.message.contains("expected")),
            "{source}: {diagnostics:#?}");
    }
}
