use super::*;

#[test]
fn empty_array_lowers_without_fabricated_fields() {
    let expression = aggregate_expr("put-array", "Array[0, Int]", vec![])
        .expect("empty array lowering")
        .expect("array expression");
    let NativeExpr::Construct {
        descriptor, fields, ..
    } = expression
    else {
        panic!("empty fixed array must use aggregate construction");
    };
    assert!(fields.is_empty());
    assert!(descriptor.fields().is_empty());
    assert_eq!(descriptor.managed().size(), 1);
}

#[test]
fn fixed_arrays_are_closed_native_managed_types() {
    let empty = native_type("Array[0, Int]")
        .expect("fixed array type")
        .expect("native fixed array");
    let nested = native_type("Array[2, List[Int]]")
        .expect("nested fixed array type")
        .expect("native nested fixed array");

    assert!(matches!(empty, NativeType::ManagedRef(_)));
    assert!(matches!(nested, NativeType::ManagedRef(_)));
    assert_eq!(
        native_type("Array[N, Int]").expect("open array syntax"),
        None
    );
}

#[test]
fn bit_string_uses_a_primitive_canonical_contract() {
    let ty = parse_type("BitString").expect("bit-string type");
    assert_eq!(type_contract(&ty, "sample.Module").unwrap(), "BitString");
}

#[test]
fn never_retains_its_uninhabited_managed_carrier() {
    assert!(matches!(
        native_type("Never").expect("Never type"),
        Some(NativeType::ManagedRef(_))
    ));
}

#[test]
fn qualified_array_types_keep_nominal_layout_contracts() {
    let ty = parse_type("std.js.Array.Array[Int]").expect("nominal array type");
    assert_eq!(
        type_contract(&ty, "").expect("nominal array contract"),
        "Apply(std.js.Array.Array;Int)"
    );
    assert!(aggregate_expr("put-array", "std.js.Array.Array[2, Int]", vec![]).is_err());
}

#[test]
fn array_lengths_never_become_inferred_generic_parameters() {
    let known = std::collections::BTreeSet::from(["Row".to_owned()]);
    for (signature, expected) in [
        ("Array[0, Row]", vec![]),
        ("List[Array[12, T]]", vec!["T"]),
        ("(Array[2, T]) -> Array[3, Array[0, U]]", vec!["T", "U"]),
        ("Array[N, T]", vec!["N", "T"]),
        ("user.Array[T, U]", vec!["T", "U"]),
    ] {
        let mut inferred = std::collections::BTreeSet::new();
        open_type_parameters_with_nominals(signature, &known, &mut inferred).unwrap();
        assert_eq!(
            closed_type_with_nominals(signature, &known).unwrap(),
            expected.is_empty(),
            "{signature}"
        );
        assert_eq!(
            inferred.into_iter().collect::<Vec<_>>(),
            expected,
            "{signature}"
        );
    }
    assert!(parse_type("2").is_err());
    assert!(parse_type("user.Array[2, T]").is_err());
}
