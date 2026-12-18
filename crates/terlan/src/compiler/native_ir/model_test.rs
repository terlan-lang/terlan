use std::sync::Arc;

use crate::runtime::native_image::managed::{
    encode_aggregate_layout, encode_string_literal, ManagedAggregateDescriptor, ManagedFieldType,
};

use super::NativeExpr;

#[test]
fn managed_encoding_inventory_reaches_every_nested_expression_position() {
    let descriptor = Arc::new(
        ManagedAggregateDescriptor::tuple(
            "{Option[String], Option[String], Option[String], Option[String]}",
            vec![
                ManagedFieldType::Reference(
                    crate::runtime::native_image::managed::managed_string_semantic_id(),
                );
                4
            ],
        )
        .expect("tuple descriptor"),
    );
    let tuple =
        Arc::<[u8]>::from(encode_aggregate_layout(&descriptor).expect("encode tuple descriptor"));
    let string = Arc::<[u8]>::from(encode_string_literal("value").expect("encode string"));
    let expression = NativeExpr::Let {
        bindings: vec![NativeExpr::Construct {
            descriptor,
            encoded_layout: tuple.clone(),
            fields: vec![NativeExpr::ManagedLiteral {
                encoded: string.clone(),
            }],
        }],
        body: Box::new(NativeExpr::If {
            clauses: vec![(
                NativeExpr::Bool(true),
                NativeExpr::ManagedOperation {
                    encoded: string.clone(),
                    args: vec![NativeExpr::MakeClosure {
                        encoded: string.clone(),
                        captures: vec![NativeExpr::ManagedLiteral {
                            encoded: string.clone(),
                        }],
                    }],
                },
            )],
        }),
    };

    let mut encodings = Vec::new();
    expression.collect_managed_encodings(&mut encodings);

    assert_eq!(
        encodings,
        [
            tuple,
            string.clone(),
            string.clone(),
            string.clone(),
            string
        ]
    );
}

#[test]
fn scalar_moves_are_scoped_to_the_selected_branch() {
    use super::NativeType;
    use NativeExpr::{Bool, If, Int, Let, Param};
    let branch = |value| Let {
        bindings: vec![Int(value), Param(1)],
        body: Box::new(Param(2)),
    };
    let expression = If {
        clauses: vec![
            (Param(0), branch(10)),
            (
                Bool(true),
                If {
                    clauses: vec![(Bool(true), branch(20))],
                },
            ),
        ],
    };
    assert_eq!(
        expression.canonical_scalar_body(&[NativeType::Bool], NativeType::Int),
        If {
            clauses: vec![(Param(0), Int(10)), (Bool(true), Int(20))]
        }
    );
}

#[test]
fn scalar_moves_never_discard_traps_or_rewrite_calls_and_invalid_slots() {
    use super::{NativeBinaryOperator, NativeType};
    use NativeExpr::{Binary, Call, Int, Let, Param};
    for binding in [
        Binary {
            operator: NativeBinaryOperator::Divide,
            operand_type: NativeType::Int,
            left: Box::new(Int(1)),
            right: Box::new(Int(0)),
        },
        Call {
            function: 0,
            args: vec![],
        },
        Param(0),
    ] {
        let expression = Let {
            bindings: vec![binding],
            body: Box::new(Int(42)),
        };
        assert_eq!(
            expression
                .clone()
                .canonical_scalar_body(&[], NativeType::Int),
            expression
        );
    }
}
