use super::*;

// These tests exercise the fail-closed boundary between syntax and semantic types.

fn empty_environment<'a>(
    alias_names: &'a HashSet<String>,
    imported_type_names: &'a HashMap<String, QualifiedTypeName>,
    imported_type_aliases: &'a HashMap<String, TypeAlias>,
    local_aliases: &'a HashMap<String, TypeAlias>,
) -> TypeResolutionEnvironment<'a> {
    TypeResolutionEnvironment {
        alias_names,
        imported_type_names,
        imported_type_aliases,
        local_aliases,
    }
}

#[test]
fn signature_loading_preserves_complete_generic_constraints() {
    let alias_names = HashSet::new();
    let imported_type_names = HashMap::new();
    let imported_type_aliases = HashMap::new();
    let local_aliases = HashMap::new();
    let scheme = function_decl_to_scheme(
        &["A".to_string()],
        "A",
        &["A".to_string()],
        &["A: Equal + Show".to_string()],
        empty_environment(
            &alias_names,
            &imported_type_names,
            &imported_type_aliases,
            &local_aliases,
        ),
    )
    .expect("valid signature");

    assert_eq!(scheme.params, vec![Type::Var(0)]);
    assert_eq!(scheme.ret, Type::Var(0));
    assert_eq!(scheme.bounds.len(), 2);
    assert_eq!(scheme.bounds[0].trait_name, "Equal");
    assert_eq!(scheme.bounds[0].trait_args, vec![Type::Var(0)]);
    assert_eq!(scheme.bounds[1].trait_name, "Show");
    assert_eq!(scheme.bounds[1].trait_args, vec![Type::Var(0)]);
}

#[test]
fn signature_loading_rejects_unrepresentable_annotations() {
    let alias_names = HashSet::new();
    let imported_type_names = HashMap::new();
    let imported_type_aliases = HashMap::new();
    let local_aliases = HashMap::new();
    let environment = || {
        empty_environment(
            &alias_names,
            &imported_type_names,
            &imported_type_aliases,
            &local_aliases,
        )
    };

    assert!(function_decl_to_scheme(
        &["Callable[Int]".to_string()],
        "Int",
        &[],
        &[],
        environment(),
    )
    .is_none());
    assert!(function_decl_to_scheme(
        &["Int".to_string()],
        "Callable[Int]",
        &[],
        &[],
        environment(),
    )
    .is_none());
}

#[test]
fn generic_constraint_loading_rejects_partial_evidence() {
    let vars = HashMap::from([("A".to_string(), 0)]);
    let alias_names = HashSet::new();

    assert!(parse_generic_bounds(&["B: Show".to_string()], &vars, &alias_names).is_none());
    assert!(parse_generic_bounds(&["A: [Int]".to_string()], &vars, &alias_names).is_none());
    assert!(parse_generic_bounds(&["[Int]".to_string()], &vars, &alias_names).is_none());
    assert!(parse_generic_bounds(&["A:".to_string()], &vars, &alias_names).is_none());
}

#[test]
fn structural_constraint_loading_is_complete_or_absent() {
    let vars = HashMap::from([("A".to_string(), 0)]);
    let alias_names = HashSet::new();

    assert!(
        parse_structural_implication_bounds(&["A".to_string()], &vars, &alias_names)
            .is_some_and(|bounds| bounds.is_empty())
    );
    let bounds = parse_structural_implication_bounds(
        &["A => {value: Int}".to_string()],
        &vars,
        &alias_names,
    )
    .expect("valid structural constraint");
    assert_eq!(bounds.len(), 1);
    assert_eq!(bounds[0].trait_name, STRUCTURAL_IMPLICATION_BOUND);
    assert_eq!(bounds[0].trait_args[0], Type::Var(0));

    assert!(parse_structural_implication_bounds(
        &["B => {value: Int}".to_string()],
        &vars,
        &alias_names,
    )
    .is_none());
    assert!(parse_structural_implication_bounds(
        &["A => Callable[Int]".to_string()],
        &vars,
        &alias_names,
    )
    .is_none());
    assert!(
        parse_structural_implication_bounds(&["A => Int".to_string()], &vars, &alias_names,)
            .is_none()
    );
}
