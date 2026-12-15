use super::*;

pub(super) fn result_ok(value: ReplValue) -> ReplValue {
    ReplValue::Record {
        name: "Ok".to_string(),
        fields: vec![("value".to_string(), value)],
    }
}

pub(super) fn result_error(code: String, message: String) -> ReplValue {
    ReplValue::Record {
        name: "Err".to_string(),
        fields: vec![(
            "reason".to_string(),
            ReplValue::Record {
                name: "Error".to_string(),
                fields: vec![
                    ("code".to_string(), ReplValue::Atom(code)),
                    ("message".to_string(), ReplValue::String(message)),
                ],
            },
        )],
    }
}

pub(super) fn decode_string_rows(value: &str) -> VmRuntimeResult<Vec<ReplValue>> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|row| {
            let row = STANDARD
                .decode(row)
                .map_err(|error| format!("error[native_helper_protocol]: {error}"))?;
            let row = String::from_utf8(row)
                .map_err(|error| format!("error[native_helper_protocol]: {error}"))?;
            let (length, values) = row.split_once('|').ok_or_else(|| {
                "error[native_helper_protocol]: string row length is missing".to_string()
            })?;
            let length = length
                .parse::<usize>()
                .map_err(|error| format!("error[native_helper_protocol]: {error}"))?;
            let values = if values.is_empty() {
                Vec::new()
            } else {
                values
                    .split(',')
                    .map(|value| decode_text(value).map(ReplValue::String))
                    .collect::<Result<Vec<_>, _>>()?
            };
            if values.len() != length {
                return Err(
                    "error[native_helper_protocol]: string row length does not match payload"
                        .into(),
                );
            }
            Ok(ReplValue::List(values))
        })
        .collect()
}

pub(super) fn decode_int_rows(value: &str) -> VmRuntimeResult<Vec<ReplValue>> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(';')
        .map(|row| {
            if row.is_empty() {
                return Ok(ReplValue::List(Vec::new()));
            }
            row.split(',')
                .map(|value| {
                    value
                        .parse::<i64>()
                        .map(ReplValue::Int)
                        .map_err(|error| format!("error[native_helper_protocol]: {error}").into())
                })
                .collect::<VmRuntimeResult<Vec<_>>>()
                .map(ReplValue::List)
        })
        .collect()
}

pub(super) fn parse_list<T>(
    values: &str,
    mut parse: impl FnMut(&str) -> Result<ReplValue, T>,
) -> VmRuntimeResult<ReplValue>
where
    T: std::fmt::Display,
{
    values
        .split(',')
        .map(|value| {
            parse(value).map_err(|error| {
                VmRuntimeError::message(format!("error[native_helper_protocol]: {error}"))
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(ReplValue::List)
}

pub(super) fn decode_record_fields(value: &str) -> VmRuntimeResult<Vec<(String, ReplValue)>> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|field| {
            let mut parts = field.splitn(3, ':');
            let name = decode_text(parts.next().ok_or_else(|| {
                "error[native_helper_protocol]: record field name is missing".to_string()
            })?)?;
            let kind = parts.next().ok_or_else(|| {
                "error[native_helper_protocol]: record field kind is missing".to_string()
            })?;
            let value = parts.next().ok_or_else(|| {
                "error[native_helper_protocol]: record field value is missing".to_string()
            })?;
            let value = match kind {
                "i" => value
                    .parse::<i64>()
                    .map(ReplValue::Int)
                    .map_err(|error| format!("error[native_helper_protocol]: {error}"))?,
                "f" => value
                    .parse::<f64>()
                    .map(|value| ReplValue::Float(value.to_string()))
                    .map_err(|error| format!("error[native_helper_protocol]: {error}"))?,
                "b" => value
                    .parse::<bool>()
                    .map(ReplValue::Bool)
                    .map_err(|error| format!("error[native_helper_protocol]: {error}"))?,
                _ => {
                    return Err(format!(
                        "error[native_helper_protocol]: unsupported record field kind `{kind}`"
                    )
                    .into())
                }
            };
            Ok((name, value))
        })
        .collect()
}

pub(super) fn decode_text(value: &str) -> VmRuntimeResult<String> {
    let bytes = STANDARD
        .decode(value)
        .map_err(|error| format!("error[native_helper_protocol]: {error}"))?;
    Ok(String::from_utf8(bytes)
        .map_err(|error| format!("error[native_helper_protocol]: {error}"))?)
}

pub(super) fn parse_u64(value: &str) -> VmRuntimeResult<u64> {
    Ok(value
        .parse::<u64>()
        .map_err(|error| format!("error[native_helper_protocol]: {error}"))?)
}
