//! Finite constructor payloads must be checked jointly, without exponential expansion.

use super::*;

#[test]
fn unmatched_open_case_requires_an_unguarded_covering_arm() {
    for (ty, branches) in [
        ("Int", "1 -> 100; 3 -> 300"),
        ("String", "\"a\" -> 100; \"c\" -> 300"),
        ("Float", "1.0 -> 100; 3.0 -> 300"),
        ("Int", "1 -> 100; _ where false -> 300"),
        ("Int", "1 -> 100; other where other > 1 -> 300"),
        ("Atom", "Atom[\"a\"] -> 100; Atom[\"c\"] -> 300"),
    ] {
        let diagnostics = check_syntax_output(&format!(
            "module fixture.OpenCoverage.\npub value(input: {ty}): Int -> case input {{ {branches} }}.\n"
        ));
        assert!(
            diagnostics.iter().any(|diagnostic| {
                matches!(diagnostic.severity, DiagSeverity::Error)
                    && diagnostic
                        .message
                        .contains("non-exhaustive case expression")
                    && diagnostic.message.contains("catch-all")
            }),
            "{ty}: {branches}: {diagnostics:?}"
        );
    }
}

#[test]
fn unmatched_open_case_accepts_explicit_defaults_and_aliases() {
    for source in [
        "pub value(input: Int): Int -> case input { 1 -> 100; _ -> 300 }.",
        "pub value(input: Int): Int -> case input { 1 -> 100; other -> other }.",
        "pub value(input: String): Int -> case input { \"a\" -> 100; _ -> 300 }.",
        "pub type Code = Int. pub value(input: Code): Int -> case input { 1 -> 100; _ -> 300 }.",
    ] {
        let diagnostics = check_syntax_output(&format!("module fixture.OpenDefault.\n{source}\n"));
        assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
    }
}

#[test]
fn unmatched_open_case_keeps_alias_domains_open() {
    let diagnostics = check_syntax_output(
        "module fixture.OpenAlias.\npub type Code = Int.\npub value(input: Code): Int -> case input { 1 -> 100; 3 -> 300 }.\n",
    );
    assert!(
        diagnostics.iter().any(|diagnostic| {
            matches!(diagnostic.severity, DiagSeverity::Error)
                && diagnostic.message.contains("catch-all")
        }),
        "a type alias cannot make the scalar domain finite: {diagnostics:?}"
    );
}

fn option_case(branches: &str) -> Vec<Diagnostic> {
    check_syntax_output_with_std_interfaces(
        &format!("module fixture.Coverage.\nimport std.core.Option.{{None, Some}}.\nimport std.core.Option.\npub value(flag: Option[Bool]): Bool -> case flag {{ {branches} }}.\n"),
        "std/core/Option.terl",
    )
}

/// Both Boolean payloads together cover Some, independently of clause order.
#[test]
fn nested_boolean_constructor_cases_are_exhaustive() {
    for branches in [
        "Some(true) -> true; Some(false) -> false; None -> false",
        "None -> false; Some(false) -> false; Some(true) -> true",
        "Some(_) -> true; None -> false",
    ] {
        let diagnostics = option_case(branches);
        assert!(diagnostics.is_empty(), "{branches}: {diagnostics:?}");
    }
}

/// Missing, repeated, and guarded alternatives cannot certify complete coverage.
#[test]
fn nested_boolean_constructor_cases_reject_incomplete_coverage() {
    for branches in [
        "Some(true) -> true; None -> false",
        "Some(false) -> false; None -> false",
        "Some(true) -> true; Some(true) -> false; None -> false",
        "Some(true) -> true; Some(false) where false -> false; None -> false",
        "Some(true) -> true; Some(false) -> false",
    ] {
        let diagnostics = option_case(branches);
        assert!(
            diagnostics
                .iter()
                .any(|error| error.message.contains("non-exhaustive case")),
            "{branches}: {diagnostics:?}"
        );
    }
}

/// Multiple tested finite fields require every combination, not merely every column.
#[test]
fn boolean_tuple_coverage_tracks_combinations() {
    for (branches, complete) in [
        (
            "{true, _} -> true; {false, true} -> true; {false, false} -> false",
            true,
        ),
        ("{true, true} -> true; {false, false} -> false", false),
    ] {
        let diagnostics = check_syntax_output(&format!("module fixture.TupleCoverage.\npub value(flags: {{Bool, Bool}}): Bool -> case flags {{ {branches} }}.\n"));
        assert_eq!(diagnostics.is_empty(), complete, "{diagnostics:?}");
    }
}

/// Alias spelling cannot make a reachable finite tuple branch appear disjoint.
#[test]
fn boolean_and_atom_alias_tuple_coverage_uses_resolved_atoms() {
    let branches = [
        "{false, BigEndian} -> 0",
        "{false, LittleEndian} -> 1",
        "{true, BigEndian} -> 2",
        "{true, LittleEndian} -> 3",
    ];
    for omitted in 0..=branches.len() {
        let selected = branches
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != omitted)
            .map(|(_, branch)| *branch)
            .collect::<Vec<_>>()
            .join("; ");
        let source = format!(
            "module fixture.AliasTupleCoverage.\n\
             pub type BigEndian = Atom[\"big\"].\n\
             pub type LittleEndian = Atom[\"little\"].\n\
             pub type EndianPolicy = BigEndian | LittleEndian.\n\
             pub value(flag: Bool, endian: EndianPolicy): Int ->\n\
             case {{flag, endian}} {{ {selected} }}.\n"
        );
        let diagnostics = check_syntax_output(&source);
        if omitted == branches.len() {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        } else {
            assert!(
                diagnostics
                    .iter()
                    .any(|error| error.message.contains("non-exhaustive case")),
                "omitted branch {omitted}: {diagnostics:?}"
            );
        }
    }
}

/// Refinement only visits tested coordinates of large finite products.
#[test]
fn wide_boolean_tuple_does_not_expand_its_cartesian_product() {
    let types = vec!["Bool"; 40].join(", ");
    let wildcards = vec!["_"; 39].join(", ");
    let source = format!("module fixture.WideCoverage.\npub value(flags: {{{types}}}): Bool -> case flags {{ {{true, {wildcards}}} -> true; {{false, {wildcards}}} -> false }}.\n");
    let diagnostics = check_syntax_output(&source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let all_true = vec!["true"; 40].join(", ");
    let source = format!("module fixture.WideLiteralCoverage.\npub value(flags: {{{types}}}): Bool -> case flags {{ {{{all_true}}} -> true; _ -> false }}.\n");
    let diagnostics = check_syntax_output(&source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Finite unions nested inside another constructor retain their full payload coverage.
#[test]
fn doubly_nested_boolean_constructor_cases_are_exhaustive() {
    let source = "module fixture.NestedCoverage.\nimport std.core.Option.{None, Some}.\nimport std.core.Option.\npub value(flag: Option[Option[Bool]]): Bool -> case flag { None -> false; Some(None) -> false; Some(Some(true)) -> true; Some(Some(false)) -> false }.\n";
    let diagnostics = check_syntax_output_with_std_interfaces(source, "std/core/Option.terl");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Constructed nested aliases must inhabit the same type the matcher accepts.
#[test]
fn nested_boolean_constructor_values_can_be_passed_to_typed_functions() {
    let source = "module fixture.NestedCalls.\nimport std.core.Option.{None, Some}.\nimport std.core.Option.\npub value(flag: Option[Option[Bool]]): Bool -> case flag { None -> false; Some(None) -> false; Some(Some(true)) -> true; Some(Some(false)) -> false }.\npub example(): Bool -> value(Some(Some(true))) and not value(Some(Some(false))) and not value(Some(None)).\n";
    let diagnostics = check_syntax_output_with_std_interfaces(source, "std/core/Option.terl");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn exact_constructor_matches_require_complete_payload_coverage() {
    for (ty, arms, complete) in [
        ("Some[Int]", "Some(n) -> n", true),
        ("Some[Int]", "Some(1) -> 1", false),
        ("Some[Int]", "Some(n) where n > 0 -> n", false),
        ("Some[Int]", "Some(1) -> 1; Some(n) -> n", true),
        ("Some[Bool]", "Some(true) -> 1", false),
        ("Some[Bool]", "Some(true) -> 1; Some(false) -> 0", true),
        ("Option[Int]", "Some(n) -> n", false),
        ("Option[Int]", "Some(n) -> n; None -> 0", true),
    ] {
        let source = format!(
            r#"module fixture.ExactConstructor.
pub type None = Atom["none"].
pub type Some[T] = {{Atom["some"], value: T}}.
pub type Option[T] = None | Some[T].
pub read(value: {ty}): Int -> case value {{ {arms} }}.
"#
        );
        let diagnostics = check_syntax_output(&source);
        if complete {
            assert!(diagnostics.is_empty(), "{source}: {diagnostics:?}");
        } else {
            assert!(
                diagnostics
                    .iter()
                    .any(|d| matches!(d.severity, DiagSeverity::Error)
                        && d.message.contains("non-exhaustive case expression")),
                "{source}: {diagnostics:?}"
            );
        }
    }
}

#[test]
fn nested_valued_union_coverage_uses_declared_arms_and_respects_guards() {
    for (branches, complete) in [
        ("Some(Side.CALL) -> 1; Some(Side.PUT) -> 2; None -> 0", true),
        ("Some(Side.PUT) -> 1; None -> 0; Some(Side.CALL) -> 2", true),
        ("Some(Side.CALL) -> 1; None -> 0", false),
        ("Some(Side.CALL) -> 1; Some(Side.PUT) -> 2", false),
        (
            "Some(Side.CALL) -> 1; Some(Side.PUT) where false -> 2; None -> 0",
            false,
        ),
        ("Some(Side.PUT) -> 1; Some(Side.PUT) -> 2; None -> 0", false),
    ] {
        let diagnostics = check_syntax_output_with_std_interfaces(&format!(
            "module fixture.SideCoverage.\nimport std.core.Option.{{None, Option, Some}}.\ntype Side: Int = CALL = 1 | PUT = 2.\npub value(x: Option[Side]): Int -> case x {{ {branches} }}.\n"
        ), "std/core/Option.terl");
        if branches == "Some(Side.CALL) -> 1; None -> 0" {
            assert!(
                diagnostics
                    .iter()
                    .any(|error| error.message.contains("Side.PUT")
                        && !error.message.contains("$const:")),
                "{diagnostics:?}"
            );
        }
        if complete {
            assert!(diagnostics.is_empty(), "{branches}: {diagnostics:?}");
        } else {
            assert!(
                diagnostics
                    .iter()
                    .any(|error| error.message.contains("non-exhaustive case")),
                "{branches}: {diagnostics:?}"
            );
        }
    }
}

#[test]
fn private_enum_coverage_ignores_same_named_types_in_unrelated_interfaces() {
    let option = include_str!("../../../../../../std/core/Option.terl");
    let other = "module fixture.Other.\npub type Direction: Int = LEFT = 1 | RIGHT = 2 | UP = 3.\n";
    let source = r#"
module fixture.Navigation.
import std.core.Option.{None, Option, Some}.
type Direction: Int = LEFT = 1 | RIGHT = 2.
pub turn(input: Option[Direction]): Int ->
    case input {
        Some(Direction.LEFT) -> -1;
        Some(Direction.RIGHT) -> 1;
        None -> 0
    }.
"#;
    for interfaces in [[option, other], [other, option]] {
        let errors = check_syntax_output_with_interfaces(source, &interfaces);
        assert!(errors.is_empty(), "{errors:#?}");
        let missing = source.replace("Some(Direction.RIGHT) -> 1;", "");
        let errors = check_syntax_output_with_interfaces(&missing, &interfaces);
        assert!(
            errors
                .iter()
                .any(|error| error.message.contains("Direction.RIGHT")
                    && !error.message.contains("Other.Direction")),
            "{errors:#?}"
        );
    }
}

#[test]
fn imported_valued_union_coverage_uses_qualified_member_identity() {
    for (branches, complete) in [
        ("Some(Side.CALL) -> 1; Some(Side.PUT) -> 2; None -> 0", true),
        ("Some(Side.CALL) -> 1; None -> 0", false),
        ("Some(Side.CALL) -> 1; Some(Side.PUT) -> 2", false),
    ] {
        let diagnostics = check_syntax_output_with_interfaces(&format!(
            "module fixture.ImportedSide.\nimport std.core.Option.{{None, Option, Some}}.\nimport fixture.Model.{{Side}}.\npub value(x: Option[Side]): Int -> case x {{ {branches} }}.\n"
        ), &[
            include_str!("../../../../../../std/core/Option.terl"),
            "module fixture.Model.\npub type Side: Int = CALL = 1 | PUT = 2.\n",
        ]);
        if complete {
            assert!(diagnostics.is_empty(), "{branches}: {diagnostics:?}");
        } else {
            assert!(
                diagnostics
                    .iter()
                    .any(|error| error.message.contains("non-exhaustive case")),
                "{branches}: {diagnostics:?}"
            );
        }
    }
}

/// A list length proof is specific to the enclosing constructor and its siblings.
#[test]
fn nested_list_partitions_do_not_mix_guards_or_unrelated_values() {
    for (ty, branches, complete) in [
        ("List[Int]", "Some([]) -> 0; Some([head | _]) -> head", true),
        ("List[Int]", "Some([_ | _]) -> 1; Some([]) -> 0", true),
        ("List[Int]", "Some([]) -> 0; Some([_]) -> 1", false),
        ("List[Int]", "Some([]) -> 0; Some([1 | _]) -> 1", false),
        (
            "List[Int]",
            "Some([]) -> 0; Some([_ | _]) where false -> 1",
            false,
        ),
        (
            "{Int, List[Int]}",
            "Some({1, []}) -> 0; Some({_, [_ | _]}) -> 1",
            false,
        ),
        (
            "{Int, List[Int]}",
            "Some({_, []}) -> 0; Some({_, [_ | _]}) -> 1",
            true,
        ),
    ] {
        let diagnostics = check_syntax_output_with_std_interfaces(
            &format!("module fixture.ListCoverage. import std.core.Option.{{None, Some}}. import std.core.Option. pub read(input: Option[{ty}]): Int -> case input {{ None -> 0; {branches} }}."),
            "std/core/Option.terl",
        );
        if complete {
            assert!(diagnostics.is_empty(), "{branches}: {diagnostics:?}");
        } else {
            assert!(
                diagnostics.iter().any(|diagnostic| diagnostic
                    .message
                    .contains("non-exhaustive case expression")),
                "{branches}: {diagnostics:?}"
            );
        }
    }
}

/// Exhaust every nonempty subset of the four shapes. The first missing
/// shape in tuple order must really be absent, even with reversed arms.
#[test]
fn list_pair_counterexamples_respect_arm_correlations() {
    let shapes = [
        "{[], []}",
        "{[], [_ | _]}",
        "{[_ | _], []}",
        "{[_ | _], [_ | _]}",
    ];
    for mask in 1usize..16 {
        let arms = shapes
            .iter()
            .enumerate()
            .rev()
            .filter(|(index, _)| mask & (1 << index) != 0)
            .map(|(index, shape)| format!("{shape} -> {index}"))
            .collect::<Vec<_>>()
            .join("; ");
        let diagnostics = check_syntax_output(&format!(
            "module fixture.Pairs. pub read(a: List[Int], b: List[Int]): Int -> case {{a, b}} {{ {arms} }}."
        ));
        if let Some(gap) = (0..4).find(|index| mask & (1 << index) == 0) {
            let first = format!("field 1 of length {}", gap / 2);
            let second = format!("field 2 of length {}", gap % 2);
            let partner_absent = mask & (1 << (gap ^ 1)) == 0;
            assert!(
                diagnostics.iter().any(|d| {
                    d.message.contains("non-exhaustive case expression")
                        && d.message.contains(&first)
                        && (partner_absent || d.message.contains(&second))
                }),
                "{arms}: {diagnostics:?}"
            );
        } else {
            assert!(diagnostics.is_empty(), "{arms}: {diagnostics:?}");
        }
    }
}
