use crate::runtime::native_image::managed::{
    decode_collection_layout, ManagedCollectionKind, ManagedFieldType, SemanticTypeId,
};
use crate::terlan_syntax::span::Span;
use crate::terlan_typeck::{
    CoreEffectSet, CoreExpr, CoreIntrinsicCall, CoreIntrinsicId, CorePrimitiveIntrinsic,
    CoreTupleTypeElem, CoreType,
};

use super::{managed_collection_layouts, managed_expression_collection_layouts};

#[test]
/// SQL synthesizes a column-name list even when the caller uses only row lists.
fn inventories_sql_projection_and_result_layouts() {
    let rows = CoreType::List(Box::new(CoreType::Named("tasks.SavedTask".into())));
    let result = CoreType::Apply {
        constructor: "Result".into(),
        args: vec![rows.clone(), CoreType::Named("Error".into())],
    };
    let query = CoreExpr::SqlQuery {
        row_type: "tasks.SavedTask".into(),
        bound_sql: "SELECT id, title FROM tasks WHERE id = $1".into(),
        parameters: vec![CoreExpr::Int(1)],
        has_target: false,
        query_kind: "select".into(),
        transaction_requirement: "autocommit_allowed".into(),
        cardinality: "many_rows".into(),
        result_type: result.contract_text(),
        result_core_type: result,
        projection_fields: vec!["id".into(), "title".into()],
    };
    let columns = CoreType::List(Box::new(CoreType::String));
    assert_eq!(
        managed_expression_collection_layouts([&query]).expect("SQL inventory"),
        managed_collection_layouts([&columns, &rows]).expect("projection and row schemas")
    );
}

#[test]
/// Affected-row writes must lower their empty projection with the inventoried layout.
fn sql_write_preserves_empty_projection_layout() {
    let result = CoreType::Apply {
        constructor: "Result".into(),
        args: vec![CoreType::Int, CoreType::Named("Error".into())],
    };
    let write = CoreExpr::SqlQuery {
        row_type: "tasks.SavedTask".into(),
        bound_sql: "DELETE FROM tasks WHERE id = $1".into(),
        parameters: vec![CoreExpr::Int(1)],
        has_target: false,
        query_kind: "delete".into(),
        transaction_requirement: "autocommit_allowed".into(),
        cardinality: "affected_rows".into(),
        result_type: result.contract_text(),
        result_core_type: result,
        projection_fields: vec![],
    };
    let (_, arguments, _) =
        super::super::transitions::process_transition(&write).expect("SQL frame");
    let projection = &arguments[super::super::transitions::SQL_CAPABILITY_PREFIX_WORDS - 2];
    let CoreExpr::Cast { expr, target_type } = projection else {
        panic!("missing column list type");
    };
    assert!(matches!(expr.as_ref(), CoreExpr::List(items) if items.is_empty()));
    assert_eq!(target_type, &CoreType::List(Box::new(CoreType::String)));
    assert_eq!(
        managed_expression_collection_layouts([&write]).unwrap(),
        managed_collection_layouts([target_type]).unwrap()
    );
}

#[test]
/// Inventories nested schemas once and emits deterministic canonical ordering.
fn inventories_nested_collection_schemas_deterministically() {
    let list = CoreType::List(Box::new(CoreType::Int));
    let map = CoreType::Apply {
        constructor: "Map".to_owned(),
        args: vec![CoreType::String, list.clone()],
    };
    let set = CoreType::Apply {
        constructor: "std.collections.Set".to_owned(),
        args: vec![CoreType::Binary],
    };

    let layouts = managed_collection_layouts([&set, &map, &list]).expect("collection inventory");
    assert_eq!(layouts.len(), 3);
    assert!(layouts.windows(2).all(|pair| pair[0] < pair[1]));
    let descriptors = layouts
        .iter()
        .map(|layout| decode_collection_layout(layout).expect("collection schema"))
        .collect::<Vec<_>>();
    assert!(descriptors
        .iter()
        .any(|descriptor| descriptor.kind() == ManagedCollectionKind::List));
    let map_descriptor = descriptors
        .iter()
        .find_map(|descriptor| descriptor.map_descriptor())
        .expect("map descriptor");
    assert_eq!(
        map_descriptor.key_type(),
        ManagedFieldType::Reference(
            SemanticTypeId::from_canonical("std.core.String").expect("string identity")
        )
    );
    assert_eq!(
        map_descriptor.value_type(),
        ManagedFieldType::Reference(
            SemanticTypeId::from_canonical(&list.contract_text()).expect("list identity")
        )
    );
}

#[test]
/// Preserves concrete reference alternatives for recursive transparent-union lists.
fn inventories_transparent_union_list_reference_variants() {
    let array = CoreType::Named("ndarray.Array".to_string());
    let nested = CoreType::List(Box::new(CoreType::Named("ndarray.Block".to_string())));
    let block = CoreType::Union(vec![array.clone(), nested.clone()]);
    let list = CoreType::List(Box::new(block));

    let layouts = managed_collection_layouts([&list]).expect("union list inventory");
    let descriptor = layouts
        .iter()
        .map(|layout| decode_collection_layout(layout).expect("collection schema"))
        .find(|descriptor| descriptor.canonical_type() == list.contract_text())
        .expect("outer union list descriptor");
    let list_descriptor = descriptor.list_descriptor().expect("list descriptor");
    let mut expected = vec![
        SemanticTypeId::from_canonical(&array.contract_text()).expect("array semantic"),
        SemanticTypeId::from_canonical(&nested.contract_text()).expect("nested semantic"),
        SemanticTypeId::from_canonical(&list.contract_text()).expect("fixpoint semantic"),
    ];
    expected.sort_unstable();

    assert_eq!(list_descriptor.reference_variants(), expected);
}

#[test]
fn recursive_union_unrolling_emits_one_schema_per_managed_semantic() {
    let leaf = CoreType::Named("ndarray.Array".to_string());
    let once = CoreType::Union(vec![
        leaf.clone(),
        CoreType::List(Box::new(CoreType::Named("ndarray.Block".to_string()))),
    ]);
    let twice = CoreType::Union(vec![leaf, CoreType::List(Box::new(once.clone()))]);
    let once_list = CoreType::List(Box::new(once));
    let twice_list = CoreType::List(Box::new(twice));

    let layouts = managed_collection_layouts([&once_list, &twice_list])
        .expect("recursive collection inventory");
    let semantics = layouts
        .iter()
        .map(|layout| {
            decode_collection_layout(layout)
                .expect("collection schema")
                .semantic_id()
        })
        .collect::<std::collections::BTreeSet<_>>();

    assert_eq!(semantics.len(), layouts.len());
}

#[test]
/// Rejects dynamic slots and malformed generic collection applications.
fn rejects_nonconcrete_collection_slots_and_invalid_arity() {
    let dynamic = CoreType::List(Box::new(CoreType::Dynamic));
    assert!(managed_collection_layouts([&dynamic])
        .expect_err("dynamic collection slot")
        .contains("native_ir.collection_type"));

    let malformed = CoreType::Apply {
        constructor: "Map".to_owned(),
        args: vec![CoreType::Int],
    };
    assert!(managed_collection_layouts([&malformed])
        .expect_err("invalid map arity")
        .contains("native_ir.collection_arity"));
}

#[test]
fn iterator_intrinsics_inventory_their_physical_list_storage() {
    let pair = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::String),
        CoreTupleTypeElem::Type(CoreType::Int),
    ]);
    let iterator = CoreExpr::Intrinsic(CoreIntrinsicCall {
        id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapIterator),
        args: vec![CoreExpr::Var("values".to_string())],
        return_type: CoreType::Apply {
            constructor: "Iterator".to_string(),
            args: vec![pair],
        },
        effects: CoreEffectSet {
            effects: Vec::new(),
        },
        span: Span { start: 0, end: 0 },
    });

    let layouts =
        managed_expression_collection_layouts([&iterator]).expect("iterator collection inventory");
    let descriptors = layouts
        .iter()
        .map(|layout| decode_collection_layout(layout).expect("iterator storage schema"))
        .collect::<Vec<_>>();

    assert!(descriptors
        .iter()
        .any(|descriptor| descriptor.canonical_type() == "List(Tuple(String,Int))"));
}

#[test]
fn inventories_checked_list_literals_with_variable_members() {
    let expression = CoreExpr::List(vec![
        CoreExpr::Binary("prefix".to_string()),
        CoreExpr::Var("body".to_string()),
    ]);

    let layouts = managed_expression_collection_layouts([&expression])
        .expect("mixed literal collection inventory");
    let descriptors = layouts
        .iter()
        .map(|layout| decode_collection_layout(layout).expect("mixed list schema"))
        .collect::<Vec<_>>();

    assert!(descriptors
        .iter()
        .any(|descriptor| descriptor.canonical_type() == "List(String)"));
}

#[test]
fn inventories_the_contextual_byte_list_for_empty_inputs() {
    let expression = CoreExpr::Intrinsic(CoreIntrinsicCall {
        id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmBytesFromList),
        args: vec![CoreExpr::List(Vec::new())],
        return_type: CoreType::Named("std.vm.Bytes.Bytes".to_owned()),
        effects: CoreEffectSet {
            effects: vec!["alloc".to_owned()],
        },
        span: Span { start: 0, end: 0 },
    });

    let layouts = managed_expression_collection_layouts([&expression])
        .expect("contextual byte-list inventory");
    let canonical = layouts
        .iter()
        .map(|layout| {
            decode_collection_layout(layout)
                .expect("byte-list schema")
                .canonical_type()
                .to_owned()
        })
        .collect::<Vec<_>>();

    assert!(canonical.contains(&"List(Int)".to_owned()));
}

#[test]
fn handle_protocols_do_not_create_layouts_until_payloads_are_stored() {
    use crate::compiler::native_ir::aggregate_types::managed_aggregate_layouts;
    let payload = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::String),
        CoreTupleTypeElem::Type(CoreType::List(Box::new(CoreType::Bool))),
    ]);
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
        let handle = CoreType::Apply {
            constructor: owner.to_string(),
            args: vec![payload.clone()],
        };
        let tuples = managed_aggregate_layouts([&handle]).unwrap();
        let collections = managed_collection_layouts([&handle]).unwrap();
        assert_eq!(tuples.len(), expected, "{owner}");
        assert_eq!(collections.len(), expected, "{owner}");
    }
}

fn record(name: &str, fields: &[(&str, CoreType)]) -> CoreType {
    CoreType::Struct {
        name: name.into(),
        fields: fields
            .iter()
            .map(|(name, ty)| crate::terlan_typeck::CoreStructTypeField {
                name: (*name).into(),
                ty: ty.clone(),
                is_private: false,
            })
            .collect(),
    }
}

#[test]
fn shared_layout_queries_visit_each_field_set_once_and_check_every_owner() {
    use super::super::aggregate_types::managed_aggregate_layouts;

    let mut tree = CoreType::List(Box::new(CoreType::Bool));
    let depth = 16;
    for level in 0..depth {
        tree = record(
            &format!("model.Node{level}"),
            &[("left", tree.clone()), ("right", tree)],
        );
    }
    let mut visited = 0;
    assert!(!tree.any_type(|_| {
        visited += 1;
        false
    }));
    assert_eq!(visited, 2 * depth + 3);
    let mut collections = super::CollectionInventory::default();
    collections.types([&tree, &tree]).unwrap();
    assert_eq!(collections.records.len(), depth);
    assert_eq!(collections.finish().len(), 1);
    assert_eq!(
        managed_aggregate_layouts([&tree, &tree]).unwrap().len(),
        depth
    );
    let CoreType::Struct { fields, .. } = &tree else {
        unreachable!()
    };
    let other = CoreType::Struct {
        name: "model.Other".into(),
        fields: fields.clone(),
    };
    assert_eq!(
        managed_aggregate_layouts([&tree, &other]).unwrap().len(),
        depth + 1
    );
    let pair = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(tree),
        CoreTupleTypeElem::Type(other),
    ]);
    assert!(pair.any_type(|part| matches!(part,CoreType::Struct {name,..} if name=="model.Other")));
}

#[test]
fn changed_and_rejected_record_fields_never_reuse_an_earlier_layout() {
    let mut value = record(
        "model.Payload",
        &[("values", CoreType::List(Box::new(CoreType::Bool)))],
    );
    let mut collections = super::CollectionInventory::default();
    collections.types([&value]).unwrap();
    let first = value.clone();
    let CoreType::Struct { fields, .. } = &mut value else {
        unreachable!()
    };
    std::sync::Arc::make_mut(fields)[0].ty = CoreType::List(Box::new(CoreType::String));
    collections.types([&value]).unwrap();
    assert_eq!(collections.finish().len(), 2);
    assert_eq!(
        super::super::aggregate_types::managed_aggregate_layouts([&first, &value])
            .unwrap()
            .len(),
        2
    );

    let malformed = record(
        "model.Payload",
        &[(
            "values",
            CoreType::Apply {
                constructor: "Array".into(),
                args: vec![],
            },
        )],
    );
    let mut retry = super::CollectionInventory::default();
    for _ in 0..2 {
        assert!(retry
            .types([&malformed])
            .unwrap_err()
            .contains("native_ir.array_size"));
    }
    let open = record("model.Payload", &[("values", CoreType::Deferred)]);
    let siblings = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(value),
        CoreTupleTypeElem::Type(open),
    ]);
    assert!(siblings.contains_deferred());
    assert!(super::NativeType::from_core(&siblings).is_none());
}
