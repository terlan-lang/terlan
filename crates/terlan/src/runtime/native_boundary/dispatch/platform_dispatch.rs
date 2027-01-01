//! Typed host-platform projections for the NativeBoundary dispatcher.

use crate::terlan_native::platform;

use super::{args::unknown_operation, DispatchError, NativeBoundaryValue};

pub(super) fn dispatch(operation: &str) -> Result<NativeBoundaryValue, DispatchError> {
    match operation {
        "std.system.platform.current" => {
            let host = platform::current();
            Ok(NativeBoundaryValue::Record {
                name: "Host".to_string(),
                fields: vec![
                    (
                        "operating_system".to_string(),
                        NativeBoundaryValue::Text(host.operating_system),
                    ),
                    (
                        "architecture".to_string(),
                        NativeBoundaryValue::Text(host.architecture),
                    ),
                    (
                        "path_separator".to_string(),
                        NativeBoundaryValue::Text(host.path_separator),
                    ),
                    (
                        "executable_suffix".to_string(),
                        NativeBoundaryValue::Text(host.executable_suffix),
                    ),
                ],
            })
        }
        _ => Err(unknown_operation(operation)),
    }
}
