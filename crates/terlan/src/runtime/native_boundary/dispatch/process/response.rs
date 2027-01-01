//! Typed process completion and error values shared by execution modes.

use super::NativeBoundaryValue;

/// Encodes a completed command without changing its exit status or captured streams.
pub(super) fn process_output(status: i64, stdout: String, stderr: String) -> NativeBoundaryValue {
    result_record(
        "Ok",
        "value",
        NativeBoundaryValue::Record {
            name: "Output".to_string(),
            fields: vec![
                ("status".to_string(), NativeBoundaryValue::Int(status)),
                ("stdout".to_string(), NativeBoundaryValue::Text(stdout)),
                ("stderr".to_string(), NativeBoundaryValue::Text(stderr)),
            ],
        },
    )
}

/// Preserves the stable process error code, message, and program identity.
pub(super) fn process_error(
    code: &str,
    message: impl Into<String>,
    program: impl Into<String>,
) -> NativeBoundaryValue {
    result_record(
        "Err",
        "reason",
        NativeBoundaryValue::Record {
            name: "ProcessError".to_string(),
            fields: vec![
                (
                    "code".to_string(),
                    NativeBoundaryValue::Atom(code.to_string()),
                ),
                (
                    "message".to_string(),
                    NativeBoundaryValue::Text(message.into()),
                ),
                (
                    "program".to_string(),
                    NativeBoundaryValue::Text(program.into()),
                ),
            ],
        },
    )
}

fn result_record(
    name: &str,
    field: &str,
    value: NativeBoundaryValue,
) -> NativeBoundaryValue {
    NativeBoundaryValue::Record {
        name: name.to_string(),
        fields: vec![(field.to_string(), value)],
    }
}
