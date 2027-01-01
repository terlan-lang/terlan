use std::collections::HashMap;

use crate::terlan_typeck::{CoreExpr, CoreType};

use super::typed_empty_lists::annotate;

#[test]
fn checked_empty_argument_annotation_preserves_concrete_types_and_effects() {
    let resolver = HashMap::from([(
        ("consume".to_string(), 1),
        vec![CoreType::List(Box::new(CoreType::String))],
    )]);
    for (inner, element, expected) in [
        (CoreExpr::List(vec![]), CoreType::Never, CoreType::String),
        (CoreExpr::List(vec![]), CoreType::Int, CoreType::Int),
        (
            CoreExpr::Call {
                function: "produce".to_string(),
                type_args: vec![],
                args: vec![],
            },
            CoreType::Never,
            CoreType::Never,
        ),
    ] {
        let mut expression = CoreExpr::Call {
            function: "consume".to_string(),
            type_args: vec![],
            args: vec![CoreExpr::Cast {
                expr: Box::new(inner.clone()),
                target_type: CoreType::List(Box::new(element)),
            }],
        };
        annotate(&mut expression, &resolver);
        let CoreExpr::Call { args, .. } = expression else {
            unreachable!()
        };
        assert_eq!(
            args,
            vec![CoreExpr::Cast {
                expr: Box::new(inner),
                target_type: CoreType::List(Box::new(expected))
            }]
        );
    }
}

#[test]
fn entirely_empty_list_shapes_retain_never_elements() {
    for (expression, expected) in [
        (
            CoreExpr::List(vec![]),
            CoreType::List(Box::new(CoreType::Never)),
        ),
        (
            CoreExpr::List(vec![CoreExpr::List(vec![]), CoreExpr::List(vec![])]),
            CoreType::List(Box::new(CoreType::List(Box::new(CoreType::Never)))),
        ),
    ] {
        assert_eq!(
            super::structured_case::core_expr_type(&expression, &HashMap::new(), &HashMap::new()),
            Some(expected)
        );
    }
    let never = super::native_type(Some(&CoreType::Never), "Never").expect("Never carrier");
    assert!(matches!(never, super::NativeType::ManagedRef(_)));
    assert_ne!(never, super::NativeType::Unit);
}

#[test]
fn nested_empty_lists_recover_the_checked_nonempty_witness() {
    let empty = CoreExpr::List(Vec::new());
    let value = CoreExpr::List(vec![CoreExpr::Int(7)]);
    for items in [
        vec![empty.clone(), value.clone()],
        vec![value.clone(), empty.clone()],
        vec![empty.clone(), value, empty],
    ] {
        assert_eq!(
            super::structured_case::core_expr_type(
                &CoreExpr::List(items),
                &HashMap::new(),
                &HashMap::new(),
            ),
            Some(CoreType::List(Box::new(CoreType::List(Box::new(
                CoreType::Int
            )))))
        );
    }
}

#[test]
fn nested_list_witness_does_not_hide_unknown_or_incompatible_elements() {
    let integers = CoreExpr::List(vec![CoreExpr::Int(7)]);
    let empty = CoreExpr::List(Vec::new());
    for items in [
        vec![empty.clone(), CoreExpr::Int(7)],
        vec![integers.clone(), CoreExpr::Var("unknown".to_string())],
        vec![
            integers.clone(),
            CoreExpr::List(vec![CoreExpr::Atom("true".to_string())]),
        ],
        vec![
            integers,
            CoreExpr::Cast {
                expr: Box::new(empty),
                target_type: CoreType::List(Box::new(CoreType::Bool)),
            },
        ],
    ] {
        assert_eq!(
            super::structured_case::core_expr_type(
                &CoreExpr::List(items),
                &HashMap::new(),
                &HashMap::new(),
            ),
            None
        );
    }
}
