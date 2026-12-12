//! Resolve opaque JSON leaves after dispatch has validated ownership of the entire input.
use super::{
    decode_owned_bridge_value, dispatch_resource_error, type_error, DispatchError,
    NativeBoundaryBridgeValue as V, ResourceStore,
};
use crate::terlan_native::json::{self, Json};
use serde_json::Value;

const OPERATION: &str = "std.data.json.encode";

pub(super) fn encode(store: &ResourceStore, value: &V) -> Result<Json, DispatchError> {
    encode_tree(store, value).map(Json::from_serde)
}

/// Snapshot nested JSON handles before mutably borrowing the receiver. Scalar
/// values and top-level resource handles use the ordinary package adapter.
pub(super) fn mutate_composite(
    store: &mut ResourceStore,
    operation: &str,
    args: &[V],
) -> Result<V, DispatchError> {
    use terlan_runtime_abi::NativeResourceValue;
    let receiver = super::expect_bridge_handle(operation, args, 0)?;
    let (value, prefix) = args
        .get(1..)
        .and_then(|arguments| arguments.split_last())
        .ok_or_else(|| {
            DispatchError::new(
                "dispatch.arity",
                format!("Operation `{operation}` requires a receiver and a value."),
                0,
            )
        })?;
    let mut values = Vec::with_capacity(args.len() - 1);
    for arg in prefix {
        let decoded = decode_owned_bridge_value(operation, arg)?;
        values.push(NativeResourceValue::Value(
            super::super::value_packages::to_native(&decoded)?,
        ));
    }
    values.push(NativeResourceValue::Resource(encode(store, value)?));
    json::mutate(
        operation,
        store.json_mut(receiver).map_err(dispatch_resource_error)?,
        values,
    )?;
    Ok(V::Handle(receiver))
}

fn encode_tree(store: &ResourceStore, value: &V) -> Result<Value, DispatchError> {
    match value {
        V::Handle(handle) => store
            .json(*handle)
            .map(|json| json.as_serde().clone())
            .map_err(dispatch_resource_error),
        V::List(items) => items.iter().map(|item| encode_tree(store, item)).collect(),
        V::Map(fields) => fields
            .iter()
            .map(|(key, item)| {
                let (V::Text(key) | V::Atom(key)) = key else {
                    return Err(type_error(OPERATION, 0, "string object key"));
                };
                Ok((key.clone(), encode_tree(store, item)?))
            })
            .collect::<Result<serde_json::Map<_, _>, _>>()
            .map(Value::Object),
        V::Record { fields, .. } => fields
            .iter()
            .map(|(key, item)| Ok((key.clone(), encode_tree(store, item)?)))
            .collect::<Result<serde_json::Map<_, _>, _>>()
            .map(Value::Object),
        value => {
            let decoded = decode_owned_bridge_value(OPERATION, value)?;
            let native = super::super::value_packages::to_native(&decoded)?;
            json::encode_value(&native).map(Json::into_serde)
        }
    }
}
