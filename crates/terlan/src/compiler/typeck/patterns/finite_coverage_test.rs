//! Finite-coverage limits fail distinctly and never claim exhausted work is covered.

use super::*;

fn true_pattern() -> SyntaxPatternOutput {
    SyntaxPatternOutput {
        span: None,
        expanded_from: Vec::new(),
        kind: SyntaxPatternKind::Atom,
        arity: 0,
        text: Some("true".into()),
        children: Vec::new(),
        fields: Vec::new(),
    }
}

#[test]
fn excessive_region_inventory_reports_the_analysis_budget() {
    let error = subtract_finite_pattern(
        vec![Type::Bool; MAX_REGIONS + 1],
        &true_pattern(),
        &HashMap::new(),
    )
    .unwrap_err();
    assert_eq!(error, FiniteCoverageError::AnalysisBudget);
    assert_eq!(
        error.to_string(),
        "finite pattern coverage exceeds its analysis budget; add a covering pattern"
    );
}

#[test]
fn excessive_pattern_nesting_reports_the_nesting_budget() {
    let mut pattern = true_pattern();
    for _ in 0..=MAX_DEPTH {
        pattern = SyntaxPatternOutput {
            span: None,
            expanded_from: Vec::new(),
            kind: SyntaxPatternKind::Alias,
            arity: 1,
            text: Some("alias".into()),
            children: vec![pattern],
            fields: Vec::new(),
        };
    }
    let error = subtract_finite_pattern(vec![Type::Bool], &pattern, &HashMap::new()).unwrap_err();
    assert_eq!(error, FiniteCoverageError::NestingBudget);
    assert_eq!(
        error.to_string(),
        "finite pattern coverage exceeds its nesting budget"
    );
}

#[test]
fn bounded_refinement_preserves_the_unmatched_boolean() {
    assert_eq!(
        subtract_finite_pattern(vec![Type::Bool], &true_pattern(), &HashMap::new()).unwrap(),
        vec![Type::LiteralAtom("false".into())]
    );
}

#[test]
fn scalar_literals_do_not_cover_open_payloads() {
    for (ty, kind, text) in [
        (Type::Int, SyntaxPatternKind::Int, "1"),
        (Type::Float, SyntaxPatternKind::Float, "1.0"),
        (Type::Binary, SyntaxPatternKind::String, "title"),
        (Type::Atom, SyntaxPatternKind::Atom, "missing_field"),
    ] {
        let mut pattern = true_pattern();
        pattern.kind = kind;
        pattern.text = Some(text.into());
        assert_eq!(
            subtract_finite_pattern(vec![ty.clone()], &pattern, &HashMap::new()).unwrap(),
            vec![ty.clone()],
        );
        pattern.kind = SyntaxPatternKind::Wildcard;
        assert!(subtract_finite_pattern(vec![ty], &pattern, &HashMap::new())
            .unwrap()
            .is_empty());
    }
}

#[test]
fn matching_result_tags_does_not_expand_bound_error_payloads() {
    let errors = Type::Union(
        (0..16)
            .map(|i| Type::LiteralAtom(format!("e{i}")))
            .collect(),
    );
    let tagged = |name: &str, ty| {
        Type::Tuple(vec![
            Type::LiteralAtom(constructor_pattern_atom_name(name)),
            ty,
        ])
    };
    let result = Type::Union(vec![tagged("Ok", Type::Int), tagged("Err", errors)]);
    let binding = SyntaxPatternOutput {
        kind: SyntaxPatternKind::Var,
        text: Some("err".into()),
        ..true_pattern()
    };
    let err = SyntaxPatternOutput {
        kind: SyntaxPatternKind::Constructor,
        text: Some("Err".into()),
        arity: 1,
        children: vec![binding],
        ..true_pattern()
    };
    let pattern = SyntaxPatternOutput {
        kind: SyntaxPatternKind::Tuple,
        text: None,
        arity: 4,
        children: vec![err; 4],
        ..true_pattern()
    };
    let aliases = HashMap::new();
    let remaining =
        subtract_finite_pattern(vec![Type::Tuple(vec![result; 4])], &pattern, &aliases).unwrap();
    assert!(!remaining.is_empty());
    let wildcard = SyntaxPatternOutput {
        kind: SyntaxPatternKind::Wildcard,
        text: None,
        ..true_pattern()
    };
    assert!(subtract_finite_pattern(remaining, &wildcard, &aliases)
        .unwrap()
        .is_empty());
}
