use super::super::super::test_support::*;

#[test]
fn singleton_defaults_accept_local_imported_and_aggregate_values() {
    let diagnostics = check_syntax_output_with_interface(
        "module consumer.\nimport provider.{Missing as Absent}.\n\
         type Local.\n\
         pub local(value: Atom = Local): Atom -> value.\n\
         pub imported(value: Atom = Absent): Atom -> value.\n\
         pub aggregate(value: {Atom, Atom} = {Absent, Local}): {Atom, Atom} -> value.\n",
        "module provider.\npub type Missing.\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn singleton_defaults_accept_standard_option_none() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "module consumer.\nimport std.core.Option.{Option, None}.\n\
         pub value(input: Option[Int] = None): Option[Int] -> input.\n",
        "std/core/Option.terl",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn singleton_defaults_reject_parameter_shadowing_in_both_orders() {
    for params in [
        "Missing: Int, value: Atom = Missing",
        "value: Atom = Missing, Missing: Int = 0",
    ] {
        let diagnostics = check_syntax_output_with_interface(
            &format!("module consumer.\nimport provider.{{Missing}}.\npub value({params}): Atom -> value.\n"),
            "module provider.\npub type Missing.\n",
        );
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.contains("must be a compile-time constant")),
            "{diagnostics:?}"
        );
    }
}

#[test]
fn singleton_defaults_still_reject_calls_and_non_singleton_names() {
    let provider = "module provider.\npub type Missing.\npub type Present.\npub type Choice = Missing | Present.\npub opaque type Hidden = Atom[\"hidden\"].\npub type Payload[T] = {Atom[\"payload\"], T}.\npub make(): Missing -> Missing.\n";
    for default in ["make()", "Choice", "Hidden", "Payload", "Unknown"] {
        let diagnostics = check_syntax_output_with_interface(
            &format!("module consumer.\nimport provider.{{Missing, Choice, Hidden, Payload, make}}.\npub value(input: Atom = {default}): Atom -> input.\n"), provider,
        );
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.contains("must be a compile-time constant")),
            "{default}: {diagnostics:?}"
        );
    }
}

#[test]
fn singleton_defaults_still_check_the_parameter_type() {
    let diagnostics = check_syntax_output_with_interface(
        "module consumer.\nimport provider.{Missing}.\npub value(input: Int = Missing): Int -> input.\n",
        "module provider.\npub type Missing.\n",
    );
    assert!(
        diagnostics.iter().any(
            |d| d.message.contains("default value for parameter `input`")
                && !d.message.contains("compile-time constant")
        ),
        "{diagnostics:?}"
    );
}

#[test]
fn singleton_defaults_accept_constructor_parameters() {
    let diagnostics = check_syntax_output_with_interface(
        "module consumer.\nimport provider.{Missing}.\npub type Wrapper = {value: Atom}.\npub constructor Wrapper { (value: Atom = Missing): Wrapper -> Wrapper(value) }.\n",
        "module provider.\npub type Missing.\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}
