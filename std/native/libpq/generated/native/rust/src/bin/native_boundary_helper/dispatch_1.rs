use super::*;

pub(super) fn accepts_chunk_1(operation: &str) -> bool {
    matches!(
        operation,
        "postgres.libpq.result.status"
            | "postgres.libpq.result.row_count"
            | "postgres.libpq.result.column_count"
            | "postgres.libpq.result.select_sqlstate"
            | "postgres.libpq.result.select_column_name"
            | "postgres.libpq.result.column_oid"
            | "postgres.libpq.result.select_value"
            | "postgres.libpq.result.value_length"
            | "postgres.libpq.result.value_bytes"
            | "postgres.libpq.result.value_is_null"
            | "postgres.libpq.result.affected_rows"
    )
}

impl Worker {
    pub(super) fn execute_chunk_1(&mut self, request: Request) -> String {
        match request.operation.as_str() {
            "postgres.libpq.result.status" => {
                let [Arg::Handle(result)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "status expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.status() {
                    Ok(value) => format!("ok_int {value}"),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.row_count" => {
                let [Arg::Handle(result)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "row_count expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.row_count() {
                    Ok(value) => format!("ok_int {value}"),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.column_count" => {
                let [Arg::Handle(result)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "column_count expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.column_count() {
                    Ok(value) => format!("ok_int {value}"),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.select_sqlstate" => {
                let [Arg::Handle(result)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "select_sqlstate expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult_mut(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.select_sqlstate() {
                    Ok(()) => "ok_unit".to_string(),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.select_column_name" => {
                let [Arg::Handle(result), Arg::Int(column)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "select_column_name expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult_mut(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.select_column_name(*column) {
                    Ok(()) => "ok_unit".to_string(),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.column_oid" => {
                let [Arg::Handle(result), Arg::Int(column)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "column_oid expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.column_oid(*column) {
                    Ok(value) => format!("ok_int {value}"),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.select_value" => {
                let [Arg::Handle(result), Arg::Int(row), Arg::Int(column)] =
                    request.args.as_slice()
                else {
                    return protocol_error(
                        "invalid_arguments",
                        "select_value expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult_mut(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.select_value(*row, *column) {
                    Ok(()) => "ok_unit".to_string(),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.value_length" => {
                let [Arg::Handle(result)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "value_length expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.value_length() {
                    Ok(value) => format!("ok_int {value}"),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.value_bytes" => {
                let [Arg::Handle(result)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "value_bytes expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.value_bytes() {
                    Ok(values) if values.is_empty() => "ok_ints".to_string(),
                    Ok(values) => format!(
                        "ok_ints {}",
                        values
                            .iter()
                            .map(i64::to_string)
                            .collect::<Vec<_>>()
                            .join(",")
                    ),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.value_is_null" => {
                let [Arg::Handle(result)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "value_is_null expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.value_is_null() {
                    Ok(value) => format!("ok_bool {value}"),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.affected_rows" => {
                let [Arg::Handle(result)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "affected_rows expects its declared arguments",
                    );
                };
                let value_result = match self.live_queryresult(result) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_result.affected_rows() {
                    Ok(value) => format!("ok_int {value}"),
                    Err(error) => native_error(&error),
                }
            }
            _ => unreachable!("operation routed to the wrong generated dispatch chunk"),
        }
    }
}
