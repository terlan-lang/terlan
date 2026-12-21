use super::*;

fn option(payload: Type) -> Type {
    Type::Union(vec![
        Type::Tuple(vec![Type::LiteralAtom("some".into()), payload]),
        Type::LiteralAtom("none".into()),
    ])
}

#[test]
fn exact_union_members_preserve_independent_parameters_in_any_order() {
    let expected = Type::Union(vec![Type::Bool, Type::Var(0), Type::Var(1)]);
    let reversed = Type::Union(vec![Type::Var(1), Type::Var(0), Type::Bool]);
    for actual in [&expected, &reversed, &Type::Var(1), &Type::Bool] {
        let mut subst = HashMap::new();
        unify(&expected, actual, &mut subst).unwrap();
        assert!(subst.is_empty(), "{subst:?}");
    }
    let concrete = Type::Union(vec![Type::Bool, Type::Int]);
    let extra = Type::Union(vec![Type::Int, Type::Binary]);
    assert!(unify(&concrete, &extra, &mut HashMap::new()).is_err());
}

#[test]
fn forwarding_a_boxed_union_does_not_specialize_its_parameters() {
    let diagnostics = crate::terlan_typeck::test_support::check_syntax_output(
        "module probe.Forward.
         struct Box[T] { value: T }.
         pub first[T](x: Box[Bool | T]): Box[Bool | T] -> x.
         pub last[T](x: Box[T | Bool]): Box[T | Bool] -> x.
         pub pair[T, U](x: Box[T | U]): Box[T | U] -> x.",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn substitutions_flatten_union_members_without_reordering_layouts() {
    let input = Type::Union(vec![Type::Var(1), Type::Binary]);
    let subst = HashMap::from([
        (1, Type::Union(vec![Type::Int, Type::Var(2)])),
        (2, Type::Union(vec![Type::Float, Type::Atom])),
    ]);
    let expected = Type::Union(vec![Type::Int, Type::Float, Type::Atom, Type::Binary]);
    let applied = apply_subst(&input, &subst);
    assert_eq!(applied, expected);
    assert_eq!(apply_subst(&applied, &subst), expected);
}

#[test]
fn fresh_union_payloads_unify_with_enclosing_context_and_reject_extra_members() {
    let actual = Type::Union(vec![Type::Var(1), option(Type::Var(0))]);
    let mut subst = HashMap::from([(1, option(Type::Var(22)))]);
    unify(&option(Type::Var(0)), &actual, &mut subst).expect("close fresh payload variables");
    assert_eq!(
        apply_subst(&Type::Var(0), &subst),
        apply_subst(&Type::Var(22), &subst)
    );
    let invalid = Type::Union(vec![Type::Var(1), Type::LiteralAtom("unrelated".into())]);
    assert!(unify(
        &option(Type::Int),
        &invalid,
        &mut HashMap::from([(1, option(Type::Int))])
    )
    .is_err());
}

#[test]
fn normalization_preserves_member_order_across_nested_groups_and_reparsing() {
    for (first, last) in [(Type::Bool, Type::Binary), (Type::Binary, Type::Bool)] {
        let middle = Type::List(Box::new(Type::Int));
        let ty = normalize_union(vec![
            first.clone(),
            Type::Union(vec![
                Type::Never,
                Type::Union(vec![middle.clone(), first.clone()]),
            ]),
            last.clone(),
        ]);
        assert_eq!(ty, Type::Union(vec![first, middle, last]));
        assert_eq!(normalize_union(vec![ty.clone()]), ty);
        let source = crate::terlan_typeck::types::signature_type(&ty);
        let reparsed = parse_type_expr(&source, &Default::default(), &mut HashMap::new(), &mut 0);
        assert_eq!(reparsed.as_ref(), Some(&ty));
    }
}
