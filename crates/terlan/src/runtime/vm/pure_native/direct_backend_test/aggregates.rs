//! Validate public aggregate and compact variant representations.
use super::*;

#[test]
fn public_boxed_union_accepts_a_named_payload_and_duplicate_metadata() {
    let member = ManagedAggregateDescriptor::record(
        "Named(app.OutOfOrder)",
        vec![("expected_message_id".into(), ManagedFieldType::Int)],
    )
    .expect("named member");
    let union = ManagedAggregateDescriptor::constructor(
        "Union(AtomLiteral(accepted),Named(app.OutOfOrder))",
        "$native.union.1",
        1,
        2,
        vec![(
            Some("value".into()),
            ManagedFieldType::Reference(semantic("Named(app.OutOfOrder)")),
        )],
    )
    .expect("boxed union");
    let atom = ManagedAggregateDescriptor::constructor(
        "Union(AtomLiteral(accepted),Named(app.OutOfOrder))",
        "$native.union.0",
        0,
        2,
        vec![(Some("value".into()), ManagedFieldType::Atom)],
    )
    .expect("boxed atom member");
    let duplicate = admitted_layout(union.clone());
    let layouts = vec![
        admitted_layout(member),
        admitted_layout(atom),
        admitted_layout(union),
        duplicate,
    ];
    let mut managed =
        ManagedExecutionRuntime::with_image_metadata(&layouts, &[], &["accepted".into()])
            .expect("boxed union runtime");
    let value = ReplValue::Record {
        name: "OutOfOrder".into(),
        fields: vec![("expected_message_id".into(), ReplValue::Int(7))],
    };
    let boundary = TvmBoundaryType::Managed(
        semantic("Union(AtomLiteral(accepted),Named(app.OutOfOrder))").bytes(),
    );
    let word = encode_public_argument(&mut managed, 97, &boundary, &value)
        .expect("encode named union payload");
    assert_eq!(
        decode_public_result(&managed, 97, &boundary, word).expect("decode named union payload"),
        value
    );
    let accepted = ReplValue::Atom("accepted".into());
    let word = encode_public_argument(&mut managed, 98, &boundary, &accepted)
        .expect("encode boxed atom member");
    assert_eq!(
        decode_public_result(&managed, 98, &boundary, word).expect("decode boxed atom member"),
        accepted
    );
}

/// Rejects recursive public graphs beyond the conversion bound before publication.
#[test]
fn public_aggregate_depth_limit_and_atom_metadata_fail_closed() {
    let end = ManagedAggregateDescriptor::constructor("app.Node", "End", 0, 2, Vec::new())
        .expect("End layout");
    let next = ManagedAggregateDescriptor::constructor(
        "app.Node",
        "Next",
        1,
        2,
        vec![(
            Some("next".to_string()),
            ManagedFieldType::Reference(semantic("app.Node")),
        )],
    )
    .expect("Next layout");
    let atom = ManagedAggregateDescriptor::record(
        "app.Tagged",
        vec![("tag".to_string(), ManagedFieldType::Atom)],
    )
    .expect("atom layout");
    let mut layouts = vec![end, next, atom]
        .into_iter()
        .map(admitted_layout)
        .collect::<Vec<_>>();
    layouts.sort_by(|left, right| {
        left.semantic_id
            .cmp(&right.semantic_id)
            .then_with(|| left.encoded_layout.cmp(&right.encoded_layout))
    });
    let mut managed =
        ManagedExecutionRuntime::with_image_layouts(&layouts).expect("recursive runtime");
    let mut value = ReplValue::Record {
        name: "End".to_string(),
        fields: Vec::new(),
    };
    for _ in 0..258 {
        value = ReplValue::Record {
            name: "Next".to_string(),
            fields: vec![("next".to_string(), value)],
        };
    }
    let node = TvmBoundaryType::Managed(semantic("app.Node").bytes());
    assert!(encode_public_argument(&mut managed, 95, &node, &value)
        .expect_err("depth limit")
        .contains(
            "execution_shard.managed_budget]: public conversion depth 257 exceeds limit 256"
        ));
    assert_eq!(managed.heap_usage(95), Some((0, 0)));

    let tagged = ReplValue::Record {
        name: "Tagged".to_string(),
        fields: vec![("tag".to_string(), ReplValue::Atom("ready".to_string()))],
    };
    let tagged_boundary = TvmBoundaryType::Managed(semantic("app.Tagged").bytes());
    assert!(
        encode_public_argument(&mut managed, 96, &tagged_boundary, &tagged)
            .expect_err("missing admitted atom table")
            .contains("managed_atom")
    );
    assert_eq!(managed.heap_usage(96), Some((0, 0)));
}

#[test]
fn public_nullary_union_values_require_exact_admitted_variant_and_atom() {
    let ready =
        ManagedAggregateDescriptor::constructor("app.State", "Ready", 0, 2, Vec::new()).unwrap();
    let pending = ManagedAggregateDescriptor::constructor(
        "app.State",
        "Pending",
        1,
        2,
        vec![(Some("count".into()), ManagedFieldType::Int)],
    )
    .unwrap();
    let mut layouts = vec![admitted_layout(ready), admitted_layout(pending)];
    layouts.sort_by(|left, right| left.encoded_layout.cmp(&right.encoded_layout));
    let mut managed = ManagedExecutionRuntime::with_image_metadata(
        &layouts,
        &[],
        &["ready".into(), "pending".into(), "other".into()],
    )
    .unwrap();
    let boundary = TvmBoundaryType::Managed(semantic("app.State").bytes());
    let word = encode_public_argument(
        &mut managed,
        95,
        &boundary,
        &ReplValue::Atom("ready".into()),
    )
    .unwrap();
    assert_eq!(
        decode_public_result(&managed, 95, &boundary, word).unwrap(),
        ReplValue::Record {
            name: "Ready".into(),
            fields: Vec::new(),
        }
    );
    let compact = managed.encode_atom_value("ready").unwrap();
    assert_eq!(
        decode_public_result(&managed, 97, &boundary, compact).unwrap(),
        decode_public_result(&managed, 95, &boundary, word).unwrap(),
    );
    let unrelated = TvmBoundaryType::Managed(semantic("app.Other").bytes());
    assert!(decode_public_result(&managed, 97, &unrelated, compact).is_err());
    for name in ["pending", "other"] {
        let invalid = managed.encode_atom_value(name).unwrap();
        assert!(decode_public_result(&managed, 97, &boundary, invalid).is_err());
    }
    assert!(decode_public_result(&managed, 97, &boundary, i64::from(u32::MAX)).is_err());
    for identity in ["pending", "other", "missing"] {
        assert!(encode_public_argument(
            &mut managed,
            96,
            &boundary,
            &ReplValue::Atom(identity.into())
        )
        .is_err());
        assert_eq!(managed.heap_usage(96), Some((0, 0)));
    }
}
