//! Shared result and timeout encoding for typed VM I/O.
use super::{DispatchError, NativeBoundaryBridgeValue as Bridge};
use std::time::Duration;

fn invalid_timeout() -> DispatchError {
    DispatchError::new("io.timeout", "Expected a VM timeout", 0)
}

pub(super) fn failure(code: &str, message: String) -> Bridge {
    Bridge::Record {
        name: "Err".into(),
        fields: vec![(
            "reason".into(),
            Bridge::Record {
                name: "Error".into(),
                fields: vec![
                    ("code".into(), Bridge::Atom(code.into())),
                    ("message".into(), Bridge::Text(message)),
                ],
            },
        )],
    }
}

pub(super) fn success(value: Bridge) -> Bridge {
    Bridge::Record {
        name: "Ok".into(),
        fields: vec![("value".into(), value)],
    }
}

pub(super) fn timeout(value: &Bridge) -> Result<Option<Duration>, DispatchError> {
    let Bridge::Record { fields, .. } = value else {
        return Err(invalid_timeout());
    };
    let [(key, option)] = fields.as_slice() else {
        return Err(invalid_timeout());
    };
    if key.trim_start_matches('#') != "milliseconds" {
        return Err(invalid_timeout());
    }
    match option {
        Bridge::Record { name, fields } if name == "None" && fields.is_empty() => Ok(None),
        Bridge::Record { name, fields } if name == "Some" => {
            let [(_, Bridge::Int(ms))] = fields.as_slice() else {
                return Err(invalid_timeout());
            };
            Ok(Some(Duration::from_millis(
                (*ms).try_into().map_err(|_| invalid_timeout())?,
            )))
        }
        _ => Err(invalid_timeout()),
    }
}
