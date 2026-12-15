//! Bounded wire codec for isolated execution-shard requests and responses.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};

use super::*;

pub(super) fn encode_request(request: &Request) -> Result<Vec<u8>, String> {
    let mut output = Encoder::new();
    output.u16(PROTOCOL_VERSION);
    match request {
        Request::Run {
            image,
            entry,
            result_mode,
            program_arguments,
            storage_bindings,
        } => {
            output.u8(OPERATION_RUN);
            output.path(image)?;
            output.string(entry)?;
            output.u8(match result_mode {
                RunResultMode::Discard => 0,
                RunResultMode::Test => 1,
                RunResultMode::Script => 2,
                RunResultMode::Application => 3,
            });
            output.strings(program_arguments)?;
            output.count(storage_bindings.len())?;
            for binding in storage_bindings {
                output.string(binding.name())?;
                match binding.expected_identity() {
                    Some(identity) => {
                        output.u8(1);
                        output.bytes.extend_from_slice(&identity);
                    }
                    None => output.u8(0),
                }
                output.path(binding.directory())?;
            }
        }
        Request::Load { image } => {
            output.u8(OPERATION_LOAD);
            output.path(image)?;
        }
        Request::SupportBundle { image } => {
            output.u8(OPERATION_SUPPORT_BUNDLE);
            output.path(image)?;
        }
        Request::TestSuite(request) => {
            output.u8(OPERATION_TEST_SUITE);
            output.path(&request.image)?;
            output.count(request.entries.len())?;
            for entry in &request.entries {
                output.string(&entry.assertion_entry)?;
                output.string(&entry.fallback_entry)?;
            }
            output.count(request.helper_environment.len())?;
            for (name, path) in &request.helper_environment {
                output.string(name)?;
                output.path(path)?;
            }
            match request.benchmark {
                Some((warmup, samples)) => {
                    output.u8(1);
                    output.usize(warmup)?;
                    output.usize(samples)?;
                }
                None => output.u8(0),
            }
            output.u8(u8::from(request.capture_case_entries));
        }
        Request::MemoryFaultProbe => output.u8(OPERATION_MEMORY_FAULT_PROBE),
        Request::AbortProbe => output.u8(OPERATION_ABORT_PROBE),
    }
    output.finish()
}

pub(super) fn decode_request(bytes: &[u8]) -> Result<Request, String> {
    let mut input = Decoder::new(bytes);
    input.version()?;
    let request = match input.u8()? {
        OPERATION_RUN => {
            let image = input.path()?;
            let entry = input.string()?;
            let result_mode = match input.u8()? {
                0 => RunResultMode::Discard,
                1 => RunResultMode::Test,
                2 => RunResultMode::Script,
                3 => RunResultMode::Application,
                value => {
                    return Err(format!(
                        "error[execution_shard.protocol]: invalid result mode {value}"
                    ));
                }
            };
            let program_arguments = input.strings()?;
            let storage_count = input.count()?;
            let mut storage_bindings = Vec::with_capacity(storage_count);
            for _ in 0..storage_count {
                let name = input.string()?;
                let expected_identity = match input.u8()? {
                    0 => None,
                    1 => Some(input.array_32()?),
                    value => {
                        return Err(format!(
                            "error[execution_shard.protocol]: invalid storage identity flag {value}"
                        ));
                    }
                };
                storage_bindings.push(
                    VmStorageBinding::from_parts(name, expected_identity, input.path()?)
                        .map_err(String::from)?,
                );
            }
            Request::Run {
                image,
                entry,
                result_mode,
                program_arguments,
                storage_bindings,
            }
        }
        OPERATION_LOAD => Request::Load {
            image: input.path()?,
        },
        OPERATION_SUPPORT_BUNDLE => Request::SupportBundle {
            image: input.path()?,
        },
        OPERATION_TEST_SUITE => {
            let image = input.path()?;
            let entry_count = input.count()?;
            let mut entries = Vec::with_capacity(entry_count);
            for _ in 0..entry_count {
                entries.push(ShardTestEntry {
                    assertion_entry: input.string()?,
                    fallback_entry: input.string()?,
                });
            }
            let helper_count = input.count()?;
            let mut helper_environment = Vec::with_capacity(helper_count);
            for _ in 0..helper_count {
                helper_environment.push((input.string()?, input.path()?));
            }
            let benchmark = match input.u8()? {
                0 => None,
                1 => Some((input.usize()?, input.usize()?)),
                value => {
                    return Err(format!(
                        "error[execution_shard.protocol]: invalid benchmark flag {value}"
                    ));
                }
            };
            let capture_case_entries = match input.u8()? {
                0 => false,
                1 => true,
                value => {
                    return Err(format!(
                        "error[execution_shard.protocol]: invalid coverage flag {value}"
                    ));
                }
            };
            Request::TestSuite(ShardTestSuiteRequest {
                image,
                entries,
                helper_environment,
                benchmark,
                capture_case_entries,
            })
        }
        OPERATION_MEMORY_FAULT_PROBE => Request::MemoryFaultProbe,
        OPERATION_ABORT_PROBE => Request::AbortProbe,
        operation => {
            return Err(format!(
                "error[execution_shard.protocol]: unknown operation {operation}"
            ));
        }
    };
    input.finish()?;
    Ok(request)
}

pub(super) fn encode_response(
    response: Result<OperationResponse, String>,
) -> Result<Vec<u8>, String> {
    let mut output = Encoder::new();
    output.u16(PROTOCOL_VERSION);
    match response {
        Ok(response) => {
            output.u8(RESPONSE_SUCCESS);
            output.string(response.admission.identity())?;
            output
                .bytes
                .extend_from_slice(response.admission.descriptor_digest());
            output.count(response.admission.continuation_ids().len())?;
            for continuation in response.admission.continuation_ids() {
                output.u64(*continuation);
            }
            output.strings(&response.fields)?;
        }
        Err(error) => {
            output.u8(RESPONSE_FAILURE);
            output.string(&error)?;
        }
    }
    output.finish()
}

pub(super) fn decode_response(bytes: &[u8]) -> Result<OperationResponse, String> {
    let mut input = Decoder::new(bytes);
    input.version()?;
    let response = match input.u8()? {
        RESPONSE_SUCCESS => {
            let identity = input.string()?;
            let descriptor_digest = input.array_32()?;
            let continuation_count = input.count()?;
            let mut continuations = Vec::with_capacity(continuation_count);
            for _ in 0..continuation_count {
                continuations.push(input.u64()?);
            }
            let admission = VmSealedShardImage::new(identity, descriptor_digest)
                .map(|image| image.with_continuations(continuations))
                .map_err(|error| {
                    format!(
                        "error[execution_shard.protocol]: invalid admission evidence: {error:?}"
                    )
                })?;
            Ok(OperationResponse {
                admission,
                fields: input.strings()?,
            })
        }
        RESPONSE_FAILURE => Err(input.string()?),
        status => Err(format!(
            "error[execution_shard.protocol]: unknown response status {status}"
        )),
    };
    input.finish()?;
    response
}

pub(super) fn write_frame(
    mut output: impl Write,
    magic: &[u8; 8],
    body: &[u8],
) -> Result<(), String> {
    if body.len() > MAX_FRAME_BYTES {
        return Err(format!(
            "error[execution_shard.protocol]: frame exceeds {MAX_FRAME_BYTES} bytes"
        ));
    }
    output
        .write_all(magic)
        .and_then(|()| output.write_all(&(body.len() as u32).to_le_bytes()))
        .and_then(|()| output.write_all(body))
        .and_then(|()| output.flush())
        .map_err(|error| format!("error[execution_shard.protocol]: write frame: {error}"))
}

pub(super) fn read_frame(mut input: impl Read, magic: &[u8; 8]) -> Result<Vec<u8>, String> {
    let mut header = [0_u8; 12];
    input
        .read_exact(&mut header)
        .map_err(|error| format!("error[execution_shard.protocol]: read frame header: {error}"))?;
    if &header[..8] != magic {
        return Err("error[execution_shard.protocol]: invalid frame magic".to_string());
    }
    let length = u32::from_le_bytes(header[8..12].try_into().expect("four-byte length")) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(format!(
            "error[execution_shard.protocol]: frame length {length} exceeds {MAX_FRAME_BYTES}"
        ));
    }
    let mut body = vec![0; length];
    input
        .read_exact(&mut body)
        .map_err(|error| format!("error[execution_shard.protocol]: read frame body: {error}"))?;
    let mut trailing = [0_u8; 1];
    match input.read(&mut trailing) {
        Ok(0) => Ok(body),
        Ok(_) => Err("error[execution_shard.protocol]: trailing frame bytes".to_string()),
        Err(error) => Err(format!(
            "error[execution_shard.protocol]: read frame trailer: {error}"
        )),
    }
}

struct Encoder {
    bytes: Vec<u8>,
}

impl Encoder {
    fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn u16(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn count(&mut self, count: usize) -> Result<(), String> {
        if count > MAX_LIST_ITEMS {
            return Err(format!(
                "error[execution_shard.protocol]: list has {count} items; maximum is {MAX_LIST_ITEMS}"
            ));
        }
        self.bytes.extend_from_slice(&(count as u32).to_le_bytes());
        Ok(())
    }

    fn usize(&mut self, value: usize) -> Result<(), String> {
        let value = u64::try_from(value).map_err(|_| {
            "error[execution_shard.protocol]: usize does not fit protocol u64".to_string()
        })?;
        self.bytes.extend_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn field(&mut self, value: &[u8]) -> Result<(), String> {
        if value.len() > MAX_FIELD_BYTES {
            return Err(format!(
                "error[execution_shard.protocol]: field has {} bytes; maximum is {MAX_FIELD_BYTES}",
                value.len()
            ));
        }
        self.bytes
            .extend_from_slice(&(value.len() as u32).to_le_bytes());
        self.bytes.extend_from_slice(value);
        Ok(())
    }

    fn string(&mut self, value: &str) -> Result<(), String> {
        self.field(value.as_bytes())
    }

    fn strings(&mut self, values: &[String]) -> Result<(), String> {
        self.count(values.len())?;
        for value in values {
            self.string(value)?;
        }
        Ok(())
    }

    fn path(&mut self, value: &Path) -> Result<(), String> {
        self.field(&encode_os_string(value.as_os_str()))
    }

    fn finish(self) -> Result<Vec<u8>, String> {
        if self.bytes.len() > MAX_FRAME_BYTES {
            return Err(format!(
                "error[execution_shard.protocol]: payload has {} bytes; maximum is {MAX_FRAME_BYTES}",
                self.bytes.len()
            ));
        }
        Ok(self.bytes)
    }
}

struct Decoder<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Decoder<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn version(&mut self) -> Result<(), String> {
        let actual = self.u16()?;
        if actual != PROTOCOL_VERSION {
            return Err(format!(
                "error[execution_shard.protocol]: version {actual} does not match {PROTOCOL_VERSION}"
            ));
        }
        Ok(())
    }

    fn u8(&mut self) -> Result<u8, String> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        self.take(2)
            .map(|bytes| u16::from_le_bytes(bytes.try_into().expect("two bytes")))
    }

    fn u32(&mut self) -> Result<u32, String> {
        self.take(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("four bytes")))
    }

    fn u64(&mut self) -> Result<u64, String> {
        self.take(8)
            .map(|bytes| u64::from_le_bytes(bytes.try_into().expect("eight bytes")))
    }

    fn usize(&mut self) -> Result<usize, String> {
        usize::try_from(self.u64()?).map_err(|_| {
            "error[execution_shard.protocol]: protocol u64 does not fit usize".to_string()
        })
    }

    fn count(&mut self) -> Result<usize, String> {
        let count = self.u32()? as usize;
        if count > MAX_LIST_ITEMS {
            return Err(format!(
                "error[execution_shard.protocol]: list has {count} items; maximum is {MAX_LIST_ITEMS}"
            ));
        }
        Ok(count)
    }

    fn field(&mut self) -> Result<&'a [u8], String> {
        let length = self.u32()? as usize;
        if length > MAX_FIELD_BYTES {
            return Err(format!(
                "error[execution_shard.protocol]: field has {length} bytes; maximum is {MAX_FIELD_BYTES}"
            ));
        }
        self.take(length)
    }

    fn string(&mut self) -> Result<String, String> {
        String::from_utf8(self.field()?.to_vec())
            .map_err(|_| "error[execution_shard.protocol]: field is not UTF-8".to_string())
    }

    fn strings(&mut self) -> Result<Vec<String>, String> {
        let count = self.count()?;
        (0..count).map(|_| self.string()).collect()
    }

    fn path(&mut self) -> Result<PathBuf, String> {
        decode_os_string(self.field()?).map(PathBuf::from)
    }

    fn array_32(&mut self) -> Result<[u8; 32], String> {
        self.take(32)
            .map(|bytes| bytes.try_into().expect("32-byte array"))
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], String> {
        let end = self
            .position
            .checked_add(length)
            .ok_or_else(|| "error[execution_shard.protocol]: field length overflow".to_string())?;
        let value = self
            .bytes
            .get(self.position..end)
            .ok_or_else(|| "error[execution_shard.protocol]: truncated payload".to_string())?;
        self.position = end;
        Ok(value)
    }

    fn finish(&self) -> Result<(), String> {
        if self.position != self.bytes.len() {
            return Err("error[execution_shard.protocol]: trailing payload bytes".to_string());
        }
        Ok(())
    }
}

#[cfg(unix)]
fn encode_os_string(value: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    value.as_bytes().to_vec()
}

#[cfg(unix)]
fn decode_os_string(value: &[u8]) -> Result<OsString, String> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(value.to_vec()))
}

#[cfg(windows)]
fn encode_os_string(value: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    value
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>()
}

#[cfg(windows)]
fn decode_os_string(value: &[u8]) -> Result<OsString, String> {
    use std::os::windows::ffi::OsStringExt;
    if value.len() % 2 != 0 {
        return Err("error[execution_shard.protocol]: odd Windows path byte length".to_string());
    }
    let wide = value
        .chunks_exact(2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .collect::<Vec<_>>();
    Ok(OsString::from_wide(&wide))
}

#[cfg(not(any(unix, windows)))]
fn encode_os_string(value: &OsStr) -> Vec<u8> {
    value.to_string_lossy().as_bytes().to_vec()
}

#[cfg(not(any(unix, windows)))]
fn decode_os_string(value: &[u8]) -> Result<OsString, String> {
    String::from_utf8(value.to_vec())
        .map(OsString::from)
        .map_err(|_| "error[execution_shard.protocol]: path is not UTF-8".to_string())
}
