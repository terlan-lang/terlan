use super::*;

pub(super) fn accepts_chunk_0(operation: &str) -> bool {
    matches!(
        operation,
        "postgres.libpq.connection.start"
            | "postgres.libpq.connection.dispose"
            | "postgres.libpq.connection.socket"
            | "postgres.libpq.connection.poll_connect"
            | "postgres.libpq.connection.error_length"
            | "postgres.libpq.connection.error_bytes"
            | "postgres.libpq.connection.clear_parameters"
            | "postgres.libpq.connection.push_null"
            | "postgres.libpq.connection.push_text"
            | "postgres.libpq.connection.send_query"
            | "postgres.libpq.connection.send_batch"
            | "postgres.libpq.connection.consume_input"
            | "postgres.libpq.connection.is_busy"
            | "postgres.libpq.connection.next_result"
            | "postgres.libpq.connection.abort"
            | "postgres.libpq.result.dispose"
    )
}

impl Worker {
    pub(super) fn execute_chunk_0(&mut self, request: Request) -> String {
        match request.operation.as_str() {
            "postgres.libpq.connection.start" => {
                let [Arg::String(url)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "start expects its declared arguments",
                    );
                };
                let value = match Connection::start(url.as_str()) {
                    Ok(value) => value,
                    Err(error) => return native_error(&error),
                };
                let (id, generation) = match self.store_handle(HandleValue::Connection(value)) {
                    Ok(handle) => handle,
                    Err(error) => return error,
                };
                format!(
                    "ok_handle {} {id} {generation} {}",
                    STANDARD.encode(self.owner.as_bytes()),
                    STANDARD.encode("terlan_libpq.Driver.Connection")
                )
            }
            "postgres.libpq.connection.dispose" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "dispose_connection expects its declared arguments",
                    );
                };
                if let Err(error) = self.validate(connection, "terlan_libpq.Driver.Connection") {
                    return error;
                }
                self.release_handle(connection.id);
                "ok_unit".to_string()
            }
            "postgres.libpq.connection.socket" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "socket expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.socket() {
                    Ok(value) => format!("ok_int {value}"),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.connection.poll_connect" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "poll_connect expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.poll_connect() {
                    Ok(value) => format!("ok_int {value}"),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.connection.error_length" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "error_length expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.error_length() {
                    Ok(value) => format!("ok_int {value}"),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.connection.error_bytes" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "error_bytes expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.error_bytes() {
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
            "postgres.libpq.connection.clear_parameters" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "clear_parameters expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.clear_parameters() {
                    Ok(()) => "ok_unit".to_string(),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.connection.push_null" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "push_null expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.push_null() {
                    Ok(()) => "ok_unit".to_string(),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.connection.push_text" => {
                let [Arg::Handle(connection), Arg::String(value)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "push_text expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.push_text(value.as_str()) {
                    Ok(()) => "ok_unit".to_string(),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.connection.send_query" => {
                let [Arg::Handle(connection), Arg::String(sql)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "send_query expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.send_query(sql.as_str()) {
                    Ok(()) => "ok_unit".to_string(),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.connection.send_batch" => {
                let [Arg::Handle(connection), Arg::String(sql)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "send_batch expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.send_batch(sql.as_str()) {
                    Ok(()) => "ok_unit".to_string(),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.connection.consume_input" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "consume_input expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.consume_input() {
                    Ok(()) => "ok_unit".to_string(),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.connection.is_busy" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "is_busy expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.is_busy() {
                    Ok(value) => format!("ok_bool {value}"),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.connection.next_result" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "next_result expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                let value = match value_connection.next_result() {
                    Ok(value) => value,
                    Err(error) => return native_error(&error),
                };
                let (id, generation) = match self.store_handle(HandleValue::QueryResult(value)) {
                    Ok(handle) => handle,
                    Err(error) => return error,
                };
                format!(
                    "ok_handle {} {id} {generation} {}",
                    STANDARD.encode(self.owner.as_bytes()),
                    STANDARD.encode("terlan_libpq.Driver.QueryResult")
                )
            }
            "postgres.libpq.connection.abort" => {
                let [Arg::Handle(connection)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "abort expects its declared arguments",
                    );
                };
                let value_connection = match self.live_connection_mut(connection) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match value_connection.abort() {
                    Ok(()) => "ok_unit".to_string(),
                    Err(error) => native_error(&error),
                }
            }
            "postgres.libpq.result.dispose" => {
                let [Arg::Handle(result)] = request.args.as_slice() else {
                    return protocol_error(
                        "invalid_arguments",
                        "dispose_result expects its declared arguments",
                    );
                };
                if let Err(error) = self.validate(result, "terlan_libpq.Driver.QueryResult") {
                    return error;
                }
                self.release_handle(result.id);
                "ok_unit".to_string()
            }
            _ => unreachable!("operation routed to the wrong generated dispatch chunk"),
        }
    }
}
