use super::super::{bind_var, const_arguments::bind_integer_parameter};
use super::*;
use crate::terlan_typeck::test_support::check_syntax_output;

#[test]
fn arrays_reject_recursive_call_bindings_in_both_argument_orders() {
    for pair in ["x, #[x]", "#[x], x", "x, #[#[x]]"] {
        let errors = check_syntax_output(&format!(
            "module example.Cycle.
             choose[A](left: A, right: A): A -> left.
             pub recursive[T](x: T): T -> choose({pair})."
        ));
        assert!(
            errors.iter().any(|d| d.message.contains("recursive type")),
            "{pair}: {errors:?}"
        );
    }
    let valid = check_syntax_output(
        "module example.Pair.
         choose[A](left: A, right: A): A -> left.
         pub pair[T](x: T, y: T): Array[1, T] -> choose(#[x], #[y]).",
    );
    assert!(valid.is_empty(), "{valid:?}");
}

#[test]
fn fixed_array_occurrences_follow_element_and_size_substitutions() {
    for (size, elem) in [
        (ArraySize::Known(1), Type::Var(2)),
        (ArraySize::Param(2), Type::Bool),
    ] {
        let mut subst = HashMap::from([(2, Type::Var(3)), (3, Type::Var(4))]);
        let array = Type::Array {
            size,
            elem: Box::new(elem),
        };
        assert_eq!(
            bind_var(4, array, &mut subst).unwrap_err(),
            "recursive type"
        );
        assert!(!subst.contains_key(&4));
    }
}

#[test]
fn existential_substitutions_do_not_escape_or_hide_free_siblings() {
    let subst = HashMap::from([(1, Type::Var(2))]);
    let hidden = Type::Existential {
        params: vec![1],
        body: Box::new(Type::Var(1)),
    };
    assert!(!occurs(2, &hidden, &subst));
    assert!(occurs(2, &Type::Tuple(vec![Type::Var(1), hidden]), &subst));
}

#[test]
fn long_substitution_paths_and_repeated_size_constraints_terminate() {
    let mut subst = (0..10000).map(|id| (id, Type::Var(id + 1))).collect();
    assert!(occurs(10000, &Type::Var(0), &subst));
    assert!(!occurs(10001, &Type::Var(0), &subst));
    bind_integer_parameter(10000, Type::Var(0), &mut subst).unwrap();
    assert!(!subst.contains_key(&10000));
    bind_integer_parameter(0, Type::LiteralInt(4), &mut subst).unwrap();
    assert_eq!(subst[&10000], Type::LiteralInt(4));
    assert!(bind_integer_parameter(0, Type::LiteralInt(5), &mut subst).is_err());
}
