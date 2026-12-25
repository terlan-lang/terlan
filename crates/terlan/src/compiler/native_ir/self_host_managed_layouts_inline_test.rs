use super::*;
use crate::self_host_ir::{IrModule, IrStructLayout};

fn envelope(field: IrStructField) -> BackendEnvelope {
    BackendEnvelope {
        abi_major: 1,
        abi_minor: 2,
        target: "native".into(),
        module: IrModule {
            name: "sample.geometry".into(),
            structs: vec![IrStructLayout {
                name: "sample.geometry.Point".into(),
                type_parameters: Vec::new(),
                fields: vec![field],
            }],
            functions: Vec::new(),
        },
    }
}

#[test]
fn typed_layout_lowers_to_decodable_managed_metadata() {
    let layouts = encoded_layouts(&[envelope(IrStructField::Typed {
        name: "x".into(),
        type_name: "Int".into(),
    })])
    .expect("typed struct layout")
    .aggregates;

    let descriptor = crate::runtime::native_image::managed::decode_aggregate_layout(&layouts[0])
        .expect("decode struct layout");
    assert_eq!(descriptor.canonical_type(), "Named(sample.geometry.Point)");
    assert_eq!(descriptor.fields()[0].name(), Some("x"));
}

#[test]
fn legacy_layout_is_rejected_by_native_lowering() {
    let error = encoded_layouts(&[envelope(IrStructField::Legacy("x".into()))])
        .expect_err("legacy layout must not reach current native lowering");

    assert!(error.contains("legacy_struct_layout"), "{error}");
}

#[test]
fn conflicting_application_layouts_are_rejected() {
    let left = envelope(IrStructField::Typed {
        name: "x".into(),
        type_name: "Int".into(),
    });
    let right = envelope(IrStructField::Typed {
        name: "x".into(),
        type_name: "Float".into(),
    });

    let error = encoded_layouts(&[left, right])
        .expect_err("conflicting semantic layouts must not be admitted");

    assert!(error.contains("conflicting_struct_layout"), "{error}");
}

#[test]
fn nested_collection_types_emit_each_required_schema() {
    let mut source = envelope(IrStructField::Typed {
        name: "index".into(),
        type_name: "Map[String, List[Int]]".into(),
    });
    source.module.structs.clear();
    source
        .module
        .functions
        .push(crate::self_host_ir::IrFunction {
            module_name: "sample.geometry".into(),
            name: "index".into(),
            arity: 1,
            capture_count: 0,
            receiver_mutable: false,
            receiver_command: false,
            type_parameters: Vec::new(),
            parameters: vec![crate::self_host_ir::IrParameter {
                name: "value".into(),
                type_name: "Map[String, List[Int]]".into(),
            }],
            return_type: "Map[String, List[Int]]".into(),
            blocks: Vec::new(),
            native_symbol: Some("sample_index".into()),
        });

    let layouts = encoded_layouts(&[source])
        .expect("collection layouts")
        .collections;
    let mut canonical = layouts
        .iter()
        .map(|layout| {
            crate::runtime::native_image::managed::decode_collection_layout(layout)
                .expect("decode collection")
                .canonical_type()
                .to_owned()
        })
        .collect::<Vec<_>>();
    canonical.sort();

    assert_eq!(
        canonical,
        vec![
            "Apply(List;Int)".to_string(),
            "Apply(Map;String,Apply(List;Int))".to_string(),
        ]
    );
}

#[test]
fn declared_call_operand_collections_enter_the_layout_inventory() {
    let mut source = envelope(IrStructField::Typed {
        name: "value".into(),
        type_name: "Int".into(),
    });
    source.module.structs.clear();
    source
        .module
        .functions
        .push(crate::self_host_ir::IrFunction {
            module_name: "sample.geometry".into(),
            name: "bytes".into(),
            arity: 0,
            capture_count: 0,
            receiver_mutable: false,
            receiver_command: false,
            type_parameters: Vec::new(),
            parameters: Vec::new(),
            return_type: "Bytes".into(),
            blocks: vec![crate::self_host_ir::IrBlock {
                label: "entry".into(),
                instructions: vec![IrInstruction {
                    opcode: "call-import".into(),
                    result: Some("bytes".into()),
                    operands: vec!["std.vm.Bytes".into(), "from_list".into(), "empty".into()],
                    operand_types: vec![None, None, Some("List[Int]".into())],
                    type_name: "Bytes".into(),
                    continuation_ordinal: None,
                    try_region: None,
                }],
                terminator: crate::self_host_ir::IrTerminator {
                    opcode: "return".into(),
                    operands: vec!["bytes".into()],
                    targets: Vec::new(),
                },
            }],
            native_symbol: None,
        });

    let layouts = encoded_layouts(&[source])
        .expect("declared operand layouts")
        .collections;
    let canonical = layouts
        .iter()
        .map(|layout| {
            crate::runtime::native_image::managed::decode_collection_layout(layout)
                .expect("decode collection")
                .canonical_type()
                .to_owned()
        })
        .collect::<Vec<_>>();

    assert_eq!(canonical, vec!["Apply(List;Int)".to_owned()]);
}

#[test]
fn closed_managed_abi_types_map_to_native_references() {
    let list = native_type("List[Int]")
        .expect("closed list type")
        .expect("native list type");
    let nominal = native_type("sample.geometry.Point")
        .expect("qualified nominal type")
        .expect("native nominal type");

    assert!(matches!(list, NativeType::ManagedRef(_)));
    assert!(matches!(nominal, NativeType::ManagedRef(_)));
    assert_eq!(native_type("Point").expect("bare type syntax"), None);
    assert_eq!(
        native_type("List[Point]").expect("generic bare type syntax"),
        None
    );
}

#[test]
fn abi_list_constructors_lower_to_managed_operations() {
    let list = collection_expr(
        "put-list",
        "List[Int]",
        vec![NativeExpr::Int(1), NativeExpr::Int(2)],
    )
    .expect("list lowering")
    .expect("list operation");
    let cons = collection_expr(
        "put-list-cons",
        "List[Int]",
        vec![NativeExpr::Int(0), list.clone()],
    )
    .expect("list-cons lowering")
    .expect("list-cons operation");

    assert!(matches!(list, NativeExpr::ManagedOperation { .. }));
    assert!(matches!(cons, NativeExpr::ManagedOperation { .. }));
}

#[test]
fn abi_list_cons_requires_head_and_tail() {
    let error = collection_expr("put-list-cons", "List[Int]", vec![NativeExpr::Int(1)])
        .expect_err("invalid list-cons arity");

    assert!(error.contains("list_cons_arity"), "{error}");
}

#[test]
fn abi_tuple_constructor_lowers_to_managed_allocation() {
    let tuple = aggregate_expr(
        "put-tuple",
        "(Int, Int)",
        vec![NativeExpr::Int(1), NativeExpr::Int(2)],
    )
    .expect("tuple lowering")
    .expect("tuple expression");

    assert!(matches!(tuple, NativeExpr::Construct { fields, .. } if fields.len() == 2));
}

#[test]
fn tuple_types_are_admitted_to_native_image_metadata() {
    let mut source = envelope(IrStructField::Typed {
        name: "pair".into(),
        type_name: "(Int, String)".into(),
    });
    source.module.structs[0].name = "sample.geometry.Box".into();

    let layouts = encoded_layouts(&[source])
        .expect("aggregate layouts")
        .aggregates;
    let canonical = layouts
        .iter()
        .map(|layout| {
            crate::runtime::native_image::managed::decode_aggregate_layout(layout)
                .expect("decode aggregate layout")
                .canonical_type()
                .to_owned()
        })
        .collect::<Vec<_>>();

    assert!(canonical.contains(&"Tuple(Int,String)".to_string()));
}

#[test]
fn typed_tuple_projection_selects_scalar_managed_operation() {
    let instruction = IrInstruction {
        opcode: "get-tuple-element".into(),
        result: Some("value".into()),
        operands: vec!["pair".into(), "1".into()],
        operand_types: vec![Some("(String, Int)".into()), Some("Int".into())],
        type_name: "Int".into(),
        continuation_ordinal: None,
        try_region: None,
    };

    let expression =
        managed_instruction_expr(&instruction, vec![NativeExpr::Param(0), NativeExpr::Int(1)])
            .expect("tuple projection")
            .expect("managed projection");

    assert!(
        matches!(expression, NativeExpr::ManagedOperation { args, .. } if args == vec![NativeExpr::Param(0)])
    );
}

#[test]
fn root_binding_pattern_uses_managed_environment_projections() {
    let prepare = IrInstruction {
        opcode: "prepare-pattern".into(),
        result: Some("environment".into()),
        operands: vec![
            "subject".into(),
            "binding-pattern".into(),
            "value".into(),
            "0".into(),
        ],
        operand_types: vec![Some("Int".into()), None, None, Some("Int".into())],
        type_name: "PatternMatch".into(),
        continuation_ordinal: None,
        try_region: None,
    };
    let (environment, environment_type) =
        prepare_pattern_expr(&prepare, NativeExpr::Param(0), NativeType::Int)
            .expect("prepare root binding");
    assert!(matches!(environment, NativeExpr::Construct { .. }));

    let matched = IrInstruction {
        opcode: "pattern-matched".into(),
        result: Some("matched".into()),
        operands: vec!["environment".into()],
        operand_types: vec![Some("PatternMatch".into())],
        type_name: "Bool".into(),
        continuation_ordinal: None,
        try_region: None,
    };
    let (_, matched_type) =
        pattern_environment_expr(&matched, NativeExpr::Param(1), environment_type)
            .expect("matched projection")
            .expect("matched expression");
    assert_eq!(matched_type, NativeType::Bool);

    let binding = IrInstruction {
        opcode: "get-pattern-binding".into(),
        result: Some("value".into()),
        operands: vec!["environment".into(), "0".into()],
        operand_types: vec![Some("PatternMatch".into()), Some("Int".into())],
        type_name: "Int".into(),
        continuation_ordinal: None,
        try_region: None,
    };
    let (_, binding_type) =
        pattern_environment_expr(&binding, NativeExpr::Param(1), environment_type)
            .expect("binding projection")
            .expect("binding expression");
    assert_eq!(binding_type, NativeType::Int);
}

#[test]
fn v2_list_pattern_defers_aggregate_binding_projection() {
    let operands = vec![
        "subject".into(),
        "pattern-v2".into(),
        "list-cons-pattern".into(),
        "|".into(),
        "2".into(),
        "binding-pattern".into(),
        "head".into(),
        "0".into(),
        "wildcard-pattern".into(),
        "_".into(),
        "0".into(),
    ];
    let prepare = IrInstruction {
        opcode: "prepare-pattern".into(),
        result: Some("environment".into()),
        operand_types: (0..operands.len())
            .map(|index| (index == 0).then(|| "List[app.Widget]".into()))
            .collect(),
        operands,
        type_name: "PatternMatch".into(),
        continuation_ordinal: None,
        try_region: None,
    };
    let source_type = native_type("List[app.Widget]")
        .expect("list source type")
        .expect("native list source type");
    let (environment, environment_type) =
        prepare_pattern_expr(&prepare, NativeExpr::Param(0), source_type)
            .expect("deferred aggregate pattern environment");
    let NativeExpr::Construct { fields, .. } = environment else {
        panic!("v2 pattern environment must be managed");
    };
    assert_eq!(fields.len(), 2, "matched flag plus original subject");

    let binding = IrInstruction {
        opcode: "get-pattern-binding".into(),
        result: Some("head".into()),
        operands: vec![
            "environment".into(),
            "0".into(),
            "List[app.Widget]".into(),
            "list-cons-pattern".into(),
            "|".into(),
            "2".into(),
            "binding-pattern".into(),
            "head".into(),
            "0".into(),
            "wildcard-pattern".into(),
            "_".into(),
            "0".into(),
        ],
        operand_types: Vec::new(),
        type_name: "app.Widget".into(),
        continuation_ordinal: None,
        try_region: None,
    };
    let (_, binding_type) =
        pattern_environment_expr(&binding, NativeExpr::Param(1), environment_type)
            .expect("deferred aggregate binding projection")
            .expect("binding expression");
    assert!(matches!(binding_type, NativeType::ManagedRef(_)));
}

#[test]
fn application_types_named_like_standard_values_keep_their_abi_identity() {
    for name in [
        "BitString",
        "Bytes",
        "String",
        "Int",
        "Binary",
        "Timer",
        "Dynamic",
    ] {
        let identity = format!("sample.geometry.{name}");
        let ty = parse_type(&identity).unwrap();
        let contract = format!("Named({identity})");
        let id = SemanticTypeId::from_canonical(&contract).unwrap();
        assert_eq!(
            native_type_of(&ty).unwrap(),
            Some(NativeType::ManagedRef(id))
        );
        assert_eq!(
            managed_field_type_of(&ty, "").unwrap(),
            ManagedFieldType::Reference(id)
        );
        assert_eq!(type_contract(&ty, "").unwrap(), contract);
    }
    for name in [
        "std.vm.BitString",
        "std.vm.BitString.BitString",
        "std.binary.Binary",
    ] {
        assert_eq!(native_type(name).unwrap(), Some(NativeType::BinaryRef));
    }
    assert_eq!(
        native_type("std.vm.Bytes.Bytes").unwrap(),
        Some(NativeType::BytesRef)
    );
}

#[test]
fn collection_layout_inventory_respects_the_declaring_module() {
    for (name, args) in [("List", "Int"), ("Set", "Int"), ("Map", "Int, String")] {
        let user = format!("sample.geometry.{name}[{args}]");
        let mut layouts = LayoutInventory::default();
        layouts
            .inventory_type(&parse_type(&user).unwrap(), "", true)
            .unwrap();
        assert!(layouts.collections.is_empty());
        let standard = format!("std.collections.{name}.{name}[{args}]");
        layouts
            .inventory_type(&parse_type(&standard).unwrap(), "", true)
            .unwrap();
        assert_eq!(layouts.collections.len(), 1);
    }
    assert!(collection_expr("put-list", "sample.geometry.List[Int]", vec![]).is_err());
}

#[test]
fn missing_function_results_cannot_turn_into_dynamic_signatures() {
    for source in ["() ->", "List[() ->]", "(Int) -> () ->"] {
        assert!(parse_type(source).is_err(), "{source}");
    }
    let missing = AbiType {
        constructor: "$Function".into(),
        arguments: vec![],
    };
    assert!(native_type_of(&missing).is_err());
    let nested = AbiType {
        constructor: "List".into(),
        arguments: vec![missing],
    };
    assert!(abi_type_source(&nested).is_err());
    for valid in ["() -> Dynamic", "List[(Int) -> () -> sample.Point]"] {
        assert_eq!(abi_type_source(&parse_type(valid).unwrap()).unwrap(), valid);
    }
}

#[test]
fn handle_protocols_are_distinct_from_stored_message_layouts() {
    for (owner, expected) in [
        ("Process", 0),
        ("std.vm.Process.Entry", 0),
        ("std.vm.Process.Monitor", 0),
        ("std.vm.Process.Resource", 0),
        ("std.vm.Process.ResourceKind", 0),
        ("std.vm.Message.Message", 1),
        ("user.Process", 1),
        ("user.Entry", 1),
    ] {
        let ty = parse_type(&format!("{owner}[(String, List[Bool])]")).unwrap();
        let mut layouts = LayoutInventory::default();
        layouts.inventory_type(&ty, "", true).unwrap();
        assert_eq!(layouts.aggregates.len(), expected, "{owner}");
        assert_eq!(layouts.collections.len(), expected, "{owner}");
    }
}

#[test]
fn shared_layout_inventory_resolves_each_module_and_keeps_nested_types() {
    use crate::runtime::native_image::managed::{
        decode_aggregate_layout, decode_collection_layout,
    };
    for payload in [
        "Unit",
        "Bool",
        "Int",
        "Float",
        "Atom",
        "String",
        "Binary",
        "BitString",
        "Bytes",
        "Number",
        "List[Never]",
        "Row",
        "Ticket[Row]",
        "Signal",
        "(Bool, String)",
        "Option[String]",
        "Result[Bool, String]",
        "Set[Atom]",
        "Map[String, Int]",
        "Array[2, Bool]",
    ] {
        let field = IrStructField::Typed {
            name: "values".into(),
            type_name: format!("List[(Owner, {payload})]"),
        };
        let left = envelope(field.clone());
        let mut right = envelope(field);
        right.module.name = "other".into();
        right.module.structs[0].name = "other.Box".into();
        let layouts = encoded_layouts(&[left, right]).unwrap();
        let tuples = layouts
            .aggregates
            .iter()
            .map(|layout| {
                decode_aggregate_layout(layout)
                    .unwrap()
                    .canonical_type()
                    .to_owned()
            })
            .collect::<Vec<_>>();
        let lists = layouts
            .collections
            .iter()
            .map(|layout| {
                decode_collection_layout(layout)
                    .unwrap()
                    .canonical_type()
                    .to_owned()
            })
            .collect::<Vec<_>>();
        for module in ["sample.geometry", "other"] {
            let element = type_contract(&parse_type(payload).unwrap(), module).unwrap();
            let pair = format!("Tuple(Named({module}.Owner),{element})");
            assert!(tuples.contains(&pair), "{payload}: {tuples:?}");
            assert!(
                lists.contains(&format!("Apply(List;{pair})")),
                "{payload}: {lists:?}"
            );
        }
    }
}

#[test]
fn operand_evidence_does_not_suppress_tuple_declarations() {
    let mut layouts = LayoutInventory::default();
    let ty = parse_type("List[(Int, String)]").unwrap();
    layouts.inventory_type(&ty, "app", false).unwrap();
    assert_eq!(layouts.collections.len(), 1);
    assert!(layouts.aggregates.is_empty());
    layouts.inventory_type(&ty, "app", true).unwrap();
    assert_eq!(layouts.collections.len(), 1);
    assert_eq!(layouts.aggregates.len(), 1);
}

#[test]
fn field_operations_reuse_only_the_checked_owner_across_payloads() {
    for payload in [
        "Unit",
        "Bool",
        "Int",
        "Float",
        "Atom",
        "String",
        "Binary",
        "BitString",
        "Bytes",
        "List[Never]",
        "sample.Row",
        "sample.Ticket[sample.Row]",
        "sample.Signal",
        "(Bool, String)",
        "Option[String]",
        "Result[Bool, String]",
        "Set[Atom]",
        "Map[String, Int]",
        "Array[2, Bool]",
        "user.String",
    ] {
        let name = format!("sample.Box[{payload}]");
        let owner = native_type(&name).unwrap().unwrap();
        let other = native_type(&format!("other.Box[{payload}]"))
            .unwrap()
            .unwrap();
        let field = native_type(payload).unwrap().unwrap();
        let read = |source| aggregate_field_expr(&name, NativeExpr::Param(0), source, field, 0);
        let instruction = IrInstruction {
            opcode: "update-struct-field".into(),
            result: Some("updated".into()),
            operands: vec!["box".into(), "value".into(), "replacement".into()],
            operand_types: vec![Some(name.clone()), None, Some(payload.into())],
            type_name: name.clone(),
            continuation_ordinal: None,
            try_region: None,
        };
        let write = |source, result, expected: &str| {
            aggregate_replace_field_expr(
                &instruction,
                (NativeExpr::Param(0), source),
                (NativeExpr::Param(1), field),
                result,
                0,
                expected,
            )
        };
        let NativeType::ManagedRef(semantic) = owner else {
            panic!("{name}")
        };
        let expected_read = if field.is_managed_reference() {
            encode_aggregate_field_operation(semantic, 0)
        } else {
            encode_aggregate_scalar_field_operation(semantic, 0)
        }
        .unwrap();
        let expected_write = encode_aggregate_replace_field_operation(semantic, 0).unwrap();
        assert!(
            matches!(read(owner).unwrap().0, NativeExpr::ManagedOperation { encoded, .. } if encoded.as_ref() == expected_read)
        );
        assert!(
            matches!(write(owner, owner, payload).unwrap().0, NativeExpr::ManagedOperation { encoded, .. } if encoded.as_ref() == expected_write)
        );
        assert!(read(other).is_err(), "{payload}");
        assert!(write(other, other, payload).is_err(), "{payload}");
        assert!(write(owner, other, payload).is_err(), "{payload}");
        assert!(write(owner, owner, "other.Row").is_err(), "{payload}");
    }
}
