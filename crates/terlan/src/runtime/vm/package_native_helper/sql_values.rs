//! Shared scalar binding and result projection for both SQL execution paths.
use crate::runtime::vm::VmRuntimeResult;
use crate::terlan_native::json;
use crate::terlan_native_boundary::term::NativeBoundaryTerm;

pub(super) fn sql_parameter(term: &NativeBoundaryTerm) -> VmRuntimeResult<json::Json> {
    let value = match term {
        NativeBoundaryTerm::Text(value) => serde_json::Value::String(value.clone()),
        NativeBoundaryTerm::Int(value) => serde_json::Value::Number((*value).into()),
        NativeBoundaryTerm::Bool(value) => serde_json::Value::Bool(*value),
        NativeBoundaryTerm::Float(value) => serde_json::Number::from_f64(*value)
            .map(serde_json::Value::Number)
            .ok_or_else(|| "error[sql.parameter]: non-finite Float parameter".to_string())?,
        NativeBoundaryTerm::Atom(value) => serde_json::Value::String(value.clone()),
        NativeBoundaryTerm::Record { name, fields } if name == "None" && fields.is_empty() => {
            serde_json::Value::Null
        }
        NativeBoundaryTerm::Record { name, fields } if name == "Some" => {
            let Some((_, value)) = fields.first() else {
                return Err("error[sql.parameter]: malformed Some parameter".into());
            };
            return sql_parameter(value);
        }
        _ => return Err("error[sql.parameter]: unsupported typed SQL parameter".into()),
    };
    Ok(json::Json::from_serde(value))
}

pub(super) fn result_ok(value: NativeBoundaryTerm) -> NativeBoundaryTerm {
    NativeBoundaryTerm::Record {
        name: "Ok".to_string(),
        fields: vec![("value".to_string(), value)],
    }
}

pub(super) fn sql_error(code: &str, message: &str) -> NativeBoundaryTerm {
    NativeBoundaryTerm::Record {
        name: "Err".to_string(),
        fields: vec![(
            "reason".to_string(),
            NativeBoundaryTerm::Record {
                name: "Error".to_string(),
                fields: vec![
                    (
                        "code".to_string(),
                        NativeBoundaryTerm::Atom(code.to_string()),
                    ),
                    (
                        "message".to_string(),
                        NativeBoundaryTerm::Text(format!("{code}: {message}")),
                    ),
                ],
            },
        )],
    }
}
