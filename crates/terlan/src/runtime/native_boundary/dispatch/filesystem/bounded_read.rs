//! Allocation-bounded reads pinned to one opened regular-file identity.

use std::io::Read;

use super::{dispatch_file_error, DispatchError, NativeBoundaryValue};

use crate::terlan_native_boundary::dispatch::MAXIMUM_BOUNDED_READ_BYTES;

pub(super) fn read_bounded_file(
    operation: &str,
    path: &str,
    maximum_bytes: i64,
) -> Result<NativeBoundaryValue, DispatchError> {
    let maximum_bytes = usize::try_from(maximum_bytes).map_err(|_| invalid_limit(path))?;
    if maximum_bytes > MAXIMUM_BOUNDED_READ_BYTES {
        return Err(invalid_limit(path));
    }
    let file =
        std::fs::File::open(path).map_err(|error| dispatch_file_error(operation, path, error))?;
    read_open_file_bounded(operation, path, file, maximum_bytes)
}

fn read_open_file_bounded(
    operation: &str,
    path: &str,
    file: std::fs::File,
    maximum_bytes: usize,
) -> Result<NativeBoundaryValue, DispatchError> {
    let metadata = file
        .metadata()
        .map_err(|error| dispatch_file_error(operation, path, error))?;
    if !metadata.is_file() {
        return Err(DispatchError::new(
            "file.invalid_path",
            "bounded read requires a regular file",
            0,
        )
        .with_path(path));
    }
    if metadata.len() > maximum_bytes as u64 {
        return Err(limit_exceeded(path, maximum_bytes));
    }

    let mut bytes = Vec::with_capacity((metadata.len() as usize).min(maximum_bytes));
    file.take((maximum_bytes + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| dispatch_file_error(operation, path, error))?;
    if bytes.len() > maximum_bytes {
        return Err(limit_exceeded(path, maximum_bytes));
    }
    match operation {
        "std.io.file.read_bytes_bounded" => Ok(NativeBoundaryValue::Bytes(bytes)),
        "std.io.file.read_text_bounded" => String::from_utf8(bytes)
            .map(NativeBoundaryValue::Text)
            .map_err(|error| {
                dispatch_file_error(
                    operation,
                    path,
                    std::io::Error::new(std::io::ErrorKind::InvalidData, error),
                )
            }),
        _ => Err(DispatchError::new(
            "dispatch.unknown_operation",
            format!("unknown bounded file operation `{operation}`"),
            0,
        )),
    }
}

fn invalid_limit(path: &str) -> DispatchError {
    DispatchError::new(
        "file.invalid_limit",
        format!("bounded read limit must be between 0 and {MAXIMUM_BOUNDED_READ_BYTES} bytes"),
        0,
    )
    .with_path(path)
}

fn limit_exceeded(path: &str, maximum_bytes: usize) -> DispatchError {
    DispatchError::new(
        "file.limit_exceeded",
        format!("file exceeds bounded read limit of {maximum_bytes} bytes"),
        0,
    )
    .with_path(path)
}

#[cfg(test)]
#[path = "bounded_read_test.rs"]
mod bounded_read_test;
