//! Bounded payloads and streaming fingerprints for incremental native lowering.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{self, Write};

pub(super) const MAX_ENTRY: usize = 2 * 1024 * 1024;

pub(super) fn encode(value: &impl Serialize) -> Option<String> {
    let mut out = Limited(Vec::new());
    serde_json::to_writer(&mut out, value).ok()?;
    String::from_utf8(out.0).ok()
}

struct Limited(Vec<u8>);
impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_ENTRY - self.0.len() {
            return Err(io::Error::other("oversize IR cache entry"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn digest(value: &impl Serialize) -> Option<String> {
    let mut writer = io::BufWriter::with_capacity(8192, HashWriter(Sha256::new()));
    serde_json::to_writer(&mut writer, value).ok()?;
    Some(STANDARD.encode(writer.into_inner().ok()?.0.finalize()))
}

struct HashWriter(Sha256);
impl Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
