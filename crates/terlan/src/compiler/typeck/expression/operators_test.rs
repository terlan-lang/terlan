use super::*;

/// Concrete floating-point arithmetic must not become an ambiguous numeric receiver.
#[test]
fn arithmetic_preserves_float_results_for_receiver_dispatch() {
    for op in [
        SyntaxBinaryOp::Add,
        SyntaxBinaryOp::Sub,
        SyntaxBinaryOp::Mul,
        SyntaxBinaryOp::Div,
    ] {
        for (left, right, expected) in [
            (Type::Float, Type::Float, Type::Float),
            (Type::Float, Type::Int, Type::Float),
            (Type::Int, Type::Float, Type::Float),
            (Type::Float, Type::Number, Type::Float),
            (Type::Number, Type::Float, Type::Float),
            (Type::Var(7), Type::Int, Type::Float),
            (Type::Int, Type::Int, Type::Int),
            (Type::Number, Type::Number, Type::Number),
        ] {
            let mut errors = Vec::new();
            let actual = infer_syntax_binary_types(
                &op,
                &left,
                &right,
                &HashMap::new(),
                &mut HashMap::from([(7, Type::Float)]),
                &mut errors,
            );
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(actual, expected, "{op:?}: {left:?}, {right:?}");
        }
    }
}

/// A union member may appear on either side of equality, including nested values.
#[test]
fn equality_accepts_option_members_in_either_operand_order() {
    for expression in [
        "None == value",
        "value == None",
        "None != value",
        "value != None",
        "{None, 1} == {value, 1}",
        "{value, 1} == {None, 1}",
        "[None] == [value]",
        "[value] == [None]",
    ] {
        let source = format!("module option_equality. import std.core.Option. import std.core.Option.{{None}}. pub check(value: Option[String]): Bool -> {expression}.");
        let diagnostics =
            crate::terlan_typeck::test_support::check_syntax_output_with_std_interfaces(
                &source,
                "std/core/Option.terl",
            );
        assert!(diagnostics.is_empty(), "{expression}: {diagnostics:?}");
    }
}

/// Symmetric comparison does not make unrelated operand types compatible.
#[test]
fn equality_rejects_unrelated_operand_types_in_both_directions() {
    for (left, right) in [(Type::Bool, Type::Binary), (Type::Int, Type::Binary)] {
        for (left, right) in [(&left, &right), (&right, &left)] {
            assert!(
                unify_equality_types(left, right, &HashMap::new(), &mut HashMap::new()).is_err()
            );
        }
    }
}

/// Failed alternatives must not constrain later inference through partial bindings.
#[test]
fn equality_failure_preserves_existing_substitutions() {
    let left = Type::Tuple(vec![Type::Var(7), Type::Int]);
    let right = Type::Tuple(vec![Type::Binary, Type::Bool]);
    let mut subst = HashMap::from([(3, Type::Float)]);
    let before = subst.clone();
    assert!(unify_equality_types(&left, &right, &HashMap::new(), &mut subst).is_err());
    assert_eq!(subst, before);
}

#[test]
fn bitwise_operators_require_and_return_int() {
    let diagnostics = crate::terlan_typeck::test_support::check_syntax_output(
        "module bitwise_types.\n\
         pub binary(left: Int, right: Int): Int ->\n\
             (left & right) | (left ^ right) | (left << 1) | (right >> 1).\n\
         pub unary(value: Int): Int -> ~value.",
    );
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");

    for body in ["value & 1", "1 << value", "~value"] {
        let source = format!("module invalid_bitwise. pub invalid(value: Float): Int -> {body}.");
        let diagnostics = crate::terlan_typeck::test_support::check_syntax_output(&source);
        assert!(
            !diagnostics.is_empty(),
            "expected Int diagnostic for {body}"
        );
    }
}

#[test]
fn integer_alternatives_widen_only_at_numeric_operators() {
    let source = r#"
module numeric.Alternatives.
pub liquidity(flag: Bool): Bool ->
    let cash = 10;
    let a = if { flag -> 0; _ -> 7 };
    let b = if { flag -> 0; _ -> 6 };
    a <= cash and cash >= b and a != cash and a + b > cash.
"#;
    let diagnostics = crate::terlan_typeck::test_support::check_syntax_output(source);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    assert!(!is_numeric_operand(&Type::Union(vec![
        Type::LiteralInt(0),
        Type::Bool
    ])));
    assert!(unify(
        &Type::Union(vec![Type::LiteralInt(0), Type::LiteralInt(7)]),
        &Type::LiteralInt(10),
        &mut HashMap::new()
    )
    .is_err());
}

/// Locals and calls can expose different depths of the same recursive type.
#[test]
fn recursive_equality_preserves_each_operands_checked_shape() {
    let prefix = r#"module recursive.Equality.
type Chain = Atom["empty"] | {Atom["link"], String, Chain}.
type Other = Atom["empty"] | {Atom["link"], Bool, Other}.
type View = Chain.
link(input: String): Chain -> {Atom["link"], input, Atom["empty"]}.
view(input: String): View -> link(input).
other(): Other -> {Atom["link"], true, Atom["empty"]}.
pub check(input: String): Bool ->
    let saved = view(input);
"#;
    for (body, valid) in [
        ("link(input) == saved", true),
        ("saved == link(input)", true),
        ("other() == saved", false),
        ("saved == other()", false),
    ] {
        let diagnostics = crate::terlan_typeck::test_support::check_syntax_output(&format!(
            "{prefix}    {body}."
        ));
        assert_eq!(diagnostics.is_empty(), valid, "{body}: {diagnostics:?}");
    }
}
