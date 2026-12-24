pub(super) use super::core_expr_lowering::core_expr_from_syntax;
pub(super) use super::test_support::*;
pub(super) use super::*;
pub(super) use crate::terlan_hir::resolve_syntax_module_output;
pub(super) use crate::terlan_syntax::{parse_module_as_syntax_output, SyntaxPatternFieldOutput};

#[cfg(test)]
#[path = "core_lowering_test/interface_and_effects.rs"]
mod interface_and_effects;
#[cfg(test)]
#[path = "core_lowering_test/pattern_coverage.rs"]
mod pattern_coverage;

#[cfg(test)]
#[path = "core_lowering_test/range_operators.rs"]
mod range_operators;

#[path = "core_lowering_test/qualified_function_values.rs"]
mod qualified_function_values;

#[test]
fn checked_control_results_reach_core_before_storage_selection() {
    let source = r#"module example.
pub choose(flag: Bool, value: Term): Term -> if {flag -> value; _ -> false}.
pub reverse(flag: Bool, value: Dynamic): Dynamic -> if {flag -> false; _ -> value}.
pub same(flag: Bool, value: Int): Int -> if {flag -> value; _ -> 0}.
pub siblings(flag: Bool, value: Term, other: Dynamic): Bool ->
    let left = if {flag -> 1; _ -> 2};
    let middle = if {flag -> value; _ -> false};
    let right = if {flag -> other; _ -> false};
    left == 1 and middle == right.
pub recover(value: Term): Term -> try value { v -> v catch _ -> false }.
"#;
    let syntax = parse_module_as_syntax_output(source).unwrap();
    let resolved = resolve_syntax_module_output(&syntax).module;
    let (diagnostics, inputs) =
        super::checked_lowering::capture(|| type_check_syntax_module_output(&syntax, &resolved));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let core = inputs.lower(|| lower_syntax_module_output_to_core(&syntax, &resolved));
    let body = |name: &str| {
        let f = core.functions.iter().find(|f| f.name == name).unwrap();
        f.clauses[0].body.core_expr.as_ref().unwrap()
    };
    for (name, expected) in [
        ("choose", CoreType::Term),
        ("reverse", CoreType::Dynamic),
        ("recover", CoreType::Term),
    ] {
        assert!(
            matches!(body(name), CoreExpr::Cast {target_type, ..} if *target_type == expected),
            "{name}: {:?}",
            body(name)
        );
    }
    assert!(matches!(body("same"), CoreExpr::If { .. }));
    let CoreExpr::Let { bindings, .. } = body("siblings") else {
        panic!("missing bindings")
    };
    assert!(matches!(&bindings[0].value, CoreExpr::If { .. }));
    assert!(matches!(
        &bindings[1].value,
        CoreExpr::Cast {
            target_type: CoreType::Term,
            ..
        }
    ));
    assert!(matches!(
        &bindings[2].value,
        CoreExpr::Cast {
            target_type: CoreType::Dynamic,
            ..
        }
    ));
}
