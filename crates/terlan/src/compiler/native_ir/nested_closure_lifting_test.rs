use super::*;
use crate::terlan_typeck::CoreCaseClause;

fn branch(pattern: CorePattern, body: CoreExpr) -> CoreCaseClause {
    CoreCaseClause {
        pattern,
        guard: None,
        body,
    }
}

#[test]
fn case_result_types_use_branch_local_pattern_bindings() {
    let variables = HashMap::from([
        (
            "pair".into(),
            CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::String),
                CoreTupleTypeElem::Type(CoreType::Int),
            ]),
        ),
        ("value".into(), CoreType::Int),
    ]);
    let expression = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Var("pair".into())),
        clauses: vec![
            branch(
                CorePattern::Tuple(vec![
                    CorePattern::Var("value".into()),
                    CorePattern::Wildcard,
                ]),
                CoreExpr::Var("value".into()),
            ),
            branch(CorePattern::Wildcard, CoreExpr::Binary("fallback".into())),
        ],
    };
    assert_eq!(
        infer(&expression, &variables, &HashMap::new(), "test"),
        Some(CoreType::String)
    );
    assert_eq!(variables.get("value"), Some(&CoreType::Int));
}

#[test]
fn unknown_pattern_types_do_not_inherit_shadowed_outer_types() {
    let expression = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Var("unknown".into())),
        clauses: vec![branch(
            CorePattern::Var("value".into()),
            CoreExpr::Var("value".into()),
        )],
    };
    let variables = HashMap::from([("value".into(), CoreType::String)]);
    assert_eq!(
        infer(&expression, &variables, &HashMap::new(), "test"),
        None
    );
}

#[test]
fn different_branch_results_do_not_guess_a_capture_type() {
    let expression = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Int(1)),
        clauses: vec![
            branch(CorePattern::Int(1), CoreExpr::Binary("one".into())),
            branch(CorePattern::Wildcard, CoreExpr::Int(0)),
        ],
    };
    assert_eq!(
        infer(&expression, &HashMap::new(), &HashMap::new(), "test"),
        None
    );
}
