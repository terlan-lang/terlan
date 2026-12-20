//! Check native lookup on imported collections after indexed promotion.
use super::*;
use crate::runtime::native_image::managed::{
    encode_map_get_operation, encode_set_contains_operation, execute_managed_operation,
};

#[test]
fn public_indexed_keys_match_independent_native_arguments() {
    let key_type = ManagedFieldType::Reference(semantic("app.Pair"));
    let map = ManagedCollectionDescriptor::map(
        "Apply(Map;Named(app.Pair),Int)",
        key_type,
        ManagedFieldType::Int,
    )
    .expect("map");
    let set =
        ManagedCollectionDescriptor::set("Apply(Set;Named(app.Pair))", key_type).expect("set");
    let map_id = map.semantic_id();
    let set_id = set.semantic_id();
    let mut schemas = [admitted_collection(map), admitted_collection(set)];
    schemas.sort_by_key(|row| row.semantic_id);
    let mut managed =
        ManagedExecutionRuntime::with_image_metadata(&aggregate_layouts(), &schemas, &[])
            .expect("key schemas");
    let pair = |i| ReplValue::Tuple(vec![ReplValue::Int(i), ReplValue::Bool(true)]);
    let encode = |managed: &mut ManagedExecutionRuntime, id: SemanticTypeId, value| {
        encode_public_argument(managed, 27, &TvmBoundaryType::Managed(id.bytes()), &value)
            .expect("encode managed value")
    };
    let entries = (0..404)
        .map(|i| (pair(i), ReplValue::Int(i)))
        .chain([(pair(33), ReplValue::Int(900))])
        .collect();
    let map_word = encode(&mut managed, map_id, ReplValue::Map(entries));
    let set_word = encode(
        &mut managed,
        set_id,
        ReplValue::Set((0..404).map(pair).collect()),
    );
    let key = encode(&mut managed, semantic("app.Pair"), pair(33));
    let absent = encode(&mut managed, semantic("app.Pair"), pair(404));
    managed
        .with_public_allocation(27, |heap, layouts| {
            let get = encode_map_get_operation(map_id, false);
            let contains = encode_set_contains_operation(set_id);
            assert_eq!(
                execute_managed_operation(heap, layouts, &get, &[map_word, key]),
                Ok(900)
            );
            assert_eq!(
                execute_managed_operation(heap, layouts, &contains, &[set_word, key]),
                Ok(1)
            );
            assert_eq!(
                execute_managed_operation(heap, layouts, &contains, &[set_word, absent]),
                Ok(0)
            );
            Ok(())
        })
        .expect("native lookup");
}
