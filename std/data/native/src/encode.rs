//! Converts checked, owned data into JSON at the package boundary.
use serde_json::Value;
use terlan_runtime_abi::{NativeAdapterError, NativeValue};

/// Encodes a resource-free value supplied by a native host.
pub fn encode_value(input: &NativeValue) -> Result<crate::Json, NativeAdapterError> {
    value(input).map(crate::Json::from_serde)
}

fn value(input: &NativeValue) -> Result<Value, NativeAdapterError> {
    match input {
        NativeValue::Unit => Ok(Value::Null),
        NativeValue::Bool(b) => Ok((*b).into()),
        NativeValue::Int(n) => Ok((*n).into()),
        NativeValue::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .ok_or_else(|| invalid("non-finite JSON number")),
        NativeValue::String(s) => Ok(s.clone().into()),
        NativeValue::List(items) => items.iter().map(value).collect(),
        NativeValue::Map(fields) => fields
            .iter()
            .map(|(key, item)| {
                let (NativeValue::String(key) | NativeValue::Atom(key)) = key else {
                    return Err(invalid("JSON object keys must be strings"));
                };
                Ok((key.clone(), value(item)?))
            })
            .collect::<Result<serde_json::Map<_, _>, _>>()
            .map(Value::Object),
        NativeValue::Record { fields, .. } => fields
            .iter()
            .map(|(key, item)| Ok((key.clone(), value(item)?)))
            .collect::<Result<serde_json::Map<_, _>, _>>()
            .map(Value::Object),
        NativeValue::Atom(atom) if atom == "true" || atom == "false" => Ok((atom == "true").into()),
        NativeValue::Atom(_) => Err(invalid("atom has no JSON representation")),
        NativeValue::Bytes(_) => Err(invalid("byte buffer has no JSON representation")),
        NativeValue::Tuple(_) => Err(invalid("tuple has no JSON representation")),
    }
}

fn invalid(message: &str) -> NativeAdapterError {
    NativeAdapterError::new("json.encoding", message, 0)
}
