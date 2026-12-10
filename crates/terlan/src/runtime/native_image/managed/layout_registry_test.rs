use crate::runtime::native_image::TvmManagedLayoutDescriptor;

use super::{
    encode_aggregate_layout, ManagedAggregateDescriptor, ManagedFieldType, ManagedLayoutRegistry,
};

#[test]
fn admitted_aggregate_abi_reuses_its_decoded_descriptor() {
    let descriptor = ManagedAggregateDescriptor::record(
        "cache.Record",
        vec![("value".to_string(), ManagedFieldType::Int)],
    )
    .expect("descriptor");
    let encoded = encode_aggregate_layout(&descriptor).expect("encode");
    let registry = ManagedLayoutRegistry::from_image(
        &[TvmManagedLayoutDescriptor {
            semantic_id: descriptor.managed().semantic_id().bytes(),
            encoded_layout: encoded.clone(),
        }],
        &[],
        &[],
    )
    .expect("registry");

    let admitted = registry
        .aggregate_for_abi(&encoded)
        .expect("admitted descriptor");
    assert_eq!(admitted.as_ref(), &descriptor);
}
