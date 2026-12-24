//! Native programs shared by the tail-call and generated reentry tests.
use super::*;

#[cfg(unix)]
pub(super) fn deep_countdown_body() -> NativeExpr {
    NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Param(1),
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: 0,
                    args: vec![decrement(), increment_accumulator()],
                },
            ),
        ],
    }
}

#[cfg(unix)]
pub(super) fn deep_let_countdown_body() -> NativeExpr {
    NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Param(1),
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Let {
                    bindings: vec![increment_accumulator()],
                    body: Box::new(NativeExpr::Call {
                        function: 0,
                        args: vec![decrement(), NativeExpr::Param(2)],
                    }),
                },
            ),
        ],
    }
}

#[cfg(unix)]
pub(super) fn suspending_countdown_body() -> NativeExpr {
    NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Suspend {
                    operation: NativeTransitionOperation::Yield,
                    arguments: Vec::new(),
                    continuation_id: 91,
                    values: vec![NativeExpr::Param(1)],
                },
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: 0,
                    args: vec![decrement(), increment_accumulator()],
                },
            ),
        ],
    }
}

#[cfg(unix)]
pub(super) fn failing_countdown_body() -> NativeExpr {
    NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Divide,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(1)),
                    right: Box::new(NativeExpr::Int(0)),
                },
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: 0,
                    args: vec![decrement(), increment_accumulator()],
                },
            ),
        ],
    }
}

#[cfg(unix)]
pub(super) fn non_tail_countdown_body() -> NativeExpr {
    NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Param(1),
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Add,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Call {
                        function: 0,
                        args: vec![decrement(), NativeExpr::Param(1)],
                    }),
                    right: Box::new(NativeExpr::Int(1)),
                },
            ),
        ],
    }
}

pub(super) fn mutual_countdown_module() -> NativeModule {
    let body = |target| NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Param(1),
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: target,
                    args: vec![decrement(), increment_accumulator()],
                },
            ),
        ],
    };
    let mut first = function(body(1));
    first.name = "even".to_string();
    first.source_function = first.name.clone();
    let mut second = function(body(0));
    second.export_id = 8;
    second.name = "odd".to_string();
    second.source_function = second.name.clone();
    NativeModule {
        name: "app.Tail".to_string(),
        functions: vec![first, second],
        continuations: Vec::new(),
        managed_layouts: Vec::new(),
        managed_collections: Vec::new(),
        atoms: Vec::new(),
    }
}

#[cfg(unix)]
pub(super) fn suspending_mutual_countdown_module() -> NativeModule {
    let body = |target| NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Suspend {
                    operation: NativeTransitionOperation::Yield,
                    arguments: Vec::new(),
                    continuation_id: 91,
                    values: vec![NativeExpr::Param(1)],
                },
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: target,
                    args: vec![decrement(), increment_accumulator()],
                },
            ),
        ],
    };
    let mut first = function(body(1));
    first.name = "even".to_string();
    first.source_function = first.name.clone();
    let mut second = function(body(0));
    second.export_id = 8;
    second.name = "odd".to_string();
    second.source_function = second.name.clone();
    NativeModule {
        name: "app.Tail".to_string(),
        functions: vec![first, second],
        continuations: Vec::new(),
        managed_layouts: Vec::new(),
        managed_collections: Vec::new(),
        atoms: Vec::new(),
    }
}

#[cfg(unix)]
pub(super) fn cancelling_mutual_countdown_module() -> NativeModule {
    let body = |target| NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Suspend {
                    operation: NativeTransitionOperation::Cancellation,
                    arguments: vec![NativeExpr::Int(123)],
                    continuation_id: 93,
                    values: vec![NativeExpr::Param(1)],
                },
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: target,
                    args: vec![decrement(), increment_accumulator()],
                },
            ),
        ],
    };
    let mut first = function(body(1));
    first.name = "cancel_even".to_string();
    first.source_function = first.name.clone();
    let mut second = function(body(0));
    second.export_id = 8;
    second.name = "cancel_odd".to_string();
    second.source_function = second.name.clone();
    NativeModule {
        name: "app.Tail".to_string(),
        functions: vec![first, second],
        continuations: vec![NativeContinuation {
            id: 93,
            source_module: "app.Tail".to_string(),
            source_function: "cancel_even".to_string(),
            source_arity: 2,
            source_span: None,
            capture_names: Vec::new(),
            params: vec![NativeType::Int],
            return_type: NativeType::Int,
            body: NativeExpr::Binary {
                operator: NativeBinaryOperator::Add,
                operand_type: NativeType::Int,
                left: Box::new(NativeExpr::Param(0)),
                right: Box::new(NativeExpr::Int(1)),
            },
        }],
        managed_layouts: Vec::new(),
        managed_collections: Vec::new(),
        atoms: Vec::new(),
    }
}

#[cfg(unix)]
pub(super) fn heterogeneous_mutual_countdown_module() -> NativeModule {
    let condition = || NativeExpr::Binary {
        operator: NativeBinaryOperator::Equal,
        operand_type: NativeType::Int,
        left: Box::new(NativeExpr::Param(0)),
        right: Box::new(NativeExpr::Int(0)),
    };
    let mut narrow = function(NativeExpr::If {
        clauses: vec![
            (condition(), NativeExpr::Int(42)),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: 1,
                    args: vec![decrement(), NativeExpr::Int(0)],
                },
            ),
        ],
    });
    narrow.name = "narrow".to_string();
    narrow.source_function = narrow.name.clone();
    narrow.arity = 1;
    narrow.params = vec![NativeType::Int];
    let mut wide = function(NativeExpr::If {
        clauses: vec![
            (condition(), NativeExpr::Int(42)),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: 0,
                    args: vec![decrement()],
                },
            ),
        ],
    });
    wide.export_id = 8;
    wide.name = "wide".to_string();
    wide.source_function = wide.name.clone();
    NativeModule {
        name: "app.Tail".to_string(),
        functions: vec![narrow, wide],
        continuations: Vec::new(),
        managed_layouts: Vec::new(),
        managed_collections: Vec::new(),
        atoms: Vec::new(),
    }
}

#[cfg(unix)]
pub(super) fn managed_mutual_countdown_module() -> NativeModule {
    let managed = NativeType::ManagedRef(
        SemanticTypeId::from_canonical("TailToken").expect("managed tail token identity"),
    );
    let body = |target| NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Param(1),
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: target,
                    args: vec![decrement(), NativeExpr::Param(1)],
                },
            ),
        ],
    };
    let mut first = function(body(1));
    first.name = "managed_even".to_string();
    first.source_function = first.name.clone();
    first.params = vec![NativeType::Int, managed];
    first.return_type = managed;
    let mut second = function(body(0));
    second.export_id = 8;
    second.name = "managed_odd".to_string();
    second.source_function = second.name.clone();
    second.params = vec![NativeType::Int, managed];
    second.return_type = managed;
    NativeModule {
        name: "app.Tail".to_string(),
        functions: vec![first, second],
        continuations: Vec::new(),
        managed_layouts: Vec::new(),
        managed_collections: Vec::new(),
        atoms: Vec::new(),
    }
}

#[cfg(unix)]
pub(super) fn managed_parallel_swap_module() -> NativeModule {
    let managed = NativeType::ManagedRef(
        SemanticTypeId::from_canonical("TailToken").expect("managed tail token identity"),
    );
    let mut swap = function(NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Param(2),
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: 0,
                    args: vec![decrement(), NativeExpr::Param(2), NativeExpr::Param(1)],
                },
            ),
        ],
    });
    swap.arity = 3;
    swap.source_arity = 3;
    swap.params = vec![NativeType::Int, managed, managed];
    swap.return_type = managed;
    NativeModule {
        name: "app.Tail".to_string(),
        functions: vec![swap],
        continuations: Vec::new(),
        managed_layouts: Vec::new(),
        managed_collections: Vec::new(),
        atoms: Vec::new(),
    }
}

#[cfg(unix)]
pub(super) fn managed_aggregate_countdown_module() -> NativeModule {
    let canonical = "TailBox";
    let descriptor = Arc::new(
        ManagedAggregateDescriptor::constructor(
            canonical,
            "Box",
            0,
            1,
            vec![(Some("value".to_string()), ManagedFieldType::Int)],
        )
        .expect("tail aggregate descriptor"),
    );
    let encoded_layout = Arc::<[u8]>::from(
        encode_aggregate_layout(&descriptor).expect("encode tail aggregate descriptor"),
    );
    let managed = NativeType::ManagedRef(
        SemanticTypeId::from_canonical(canonical).expect("tail aggregate identity"),
    );
    let mut countdown = function(NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Param(1),
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: 0,
                    args: vec![decrement(), NativeExpr::Param(1)],
                },
            ),
        ],
    });
    countdown.export_id = 8;
    countdown.public = false;
    countdown.params = vec![NativeType::Int, managed];
    countdown.return_type = managed;
    let mut start = function(NativeExpr::Call {
        function: 0,
        args: vec![
            NativeExpr::Param(0),
            NativeExpr::Construct {
                descriptor,
                encoded_layout: encoded_layout.clone(),
                fields: vec![NativeExpr::Param(1)],
            },
        ],
    });
    start.name = "aggregate_start".to_string();
    start.source_function = start.name.clone();
    start.return_type = managed;
    NativeModule {
        name: "app.Tail".to_string(),
        functions: vec![countdown, start],
        continuations: Vec::new(),
        managed_layouts: vec![encoded_layout],
        managed_collections: Vec::new(),
        atoms: Vec::new(),
    }
}

#[cfg(unix)]
pub(super) fn managed_collection_countdown_module() -> NativeModule {
    let descriptor = ManagedCollectionDescriptor::list("List[Int]", ManagedFieldType::Int)
        .expect("tail collection descriptor");
    let semantic = descriptor.semantic_id();
    let encoded_layout = Arc::<[u8]>::from(
        encode_collection_layout(&descriptor).expect("encode tail collection descriptor"),
    );
    let managed = NativeType::ManagedRef(semantic);
    let mut countdown = function(NativeExpr::If {
        clauses: vec![
            (
                NativeExpr::Binary {
                    operator: NativeBinaryOperator::Equal,
                    operand_type: NativeType::Int,
                    left: Box::new(NativeExpr::Param(0)),
                    right: Box::new(NativeExpr::Int(0)),
                },
                NativeExpr::Param(1),
            ),
            (
                NativeExpr::Bool(true),
                NativeExpr::Call {
                    function: 0,
                    args: vec![decrement(), NativeExpr::Param(1)],
                },
            ),
        ],
    });
    countdown.export_id = 8;
    countdown.public = false;
    countdown.params = vec![NativeType::Int, managed];
    countdown.return_type = managed;
    let mut start = function(NativeExpr::Call {
        function: 0,
        args: vec![
            NativeExpr::Param(0),
            NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_list_from_elements_operation(semantic)),
                args: vec![
                    NativeExpr::Param(1),
                    NativeExpr::Param(2),
                    NativeExpr::Param(3),
                ],
            },
        ],
    });
    start.name = "collection_start".to_string();
    start.source_function = start.name.clone();
    start.arity = 4;
    start.source_arity = 4;
    start.params = vec![
        NativeType::Int,
        NativeType::Int,
        NativeType::Int,
        NativeType::Int,
    ];
    start.return_type = managed;
    NativeModule {
        name: "app.Tail".to_string(),
        functions: vec![countdown, start],
        continuations: Vec::new(),
        managed_layouts: Vec::new(),
        managed_collections: vec![encoded_layout],
        atoms: Vec::new(),
    }
}

#[cfg(unix)]
pub(super) fn split_mutual_countdown_modules() -> Vec<NativeModule> {
    let combined = mutual_countdown_module();
    let mut functions = combined.functions.into_iter();
    let mut even = functions.next().expect("even function");
    even.source_module = "app.TailEven".to_string();
    let mut odd = functions.next().expect("odd function");
    odd.source_module = "app.TailOdd".to_string();
    vec![
        NativeModule {
            name: "app.TailEven".to_string(),
            functions: vec![even],
            continuations: Vec::new(),
            managed_layouts: Vec::new(),
            managed_collections: Vec::new(),
            atoms: Vec::new(),
        },
        NativeModule {
            name: "app.TailOdd".to_string(),
            functions: vec![odd],
            continuations: Vec::new(),
            managed_layouts: Vec::new(),
            managed_collections: Vec::new(),
            atoms: Vec::new(),
        },
    ]
}
