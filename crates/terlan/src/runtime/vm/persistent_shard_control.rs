//! Bounded child-to-parent admission evidence for persistent execution shards.

use super::{VmRuntimeError, VmRuntimeResult};
#[cfg(test)]
use std::ffi::OsStr;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use std::fs::File;
use std::fs::{self, OpenOptions};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use std::io::Read;
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::runtime::vm::execution_shard_protocol::{
    VmSealedShardImage, VM_EXECUTION_SHARD_PROTOCOL_VERSION,
};

pub(crate) const CONTROL_DIRECTORY_ENV: &str = "TERLAN_EXECUTION_SHARD_CONTROL_DIRECTORY";
const CONTROL_OWNER_PID_ENV: &str = "TERLAN_EXECUTION_SHARD_CONTROL_OWNER_PID";

const EVENT_MAGIC: &[u8; 8] = b"TVMADMT1";
const EVENT_SUFFIX: &str = ".admission";
const MAX_EVENT_BYTES: usize = 1024 * 1024;
const MAX_IDENTITY_BYTES: usize = 64 * 1024;
const MAX_CONTINUATIONS: usize = 65_536;
static NEXT_EVENT_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
/// Parent-owned private directory used by one persistent child generation.
pub(crate) struct PersistentShardControl {
    directory: tempfile::TempDir,
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
impl PersistentShardControl {
    /// Creates a fresh channel and adds its path to a child command's environment.
    pub(crate) fn attach(command: &mut Command) -> VmRuntimeResult<Self> {
        let directory = tempfile::Builder::new()
            .prefix("terlan-execution-shard-")
            .tempdir()
            .map_err(|error| {
                VmRuntimeError::sourced(
                    "execution_shard.control",
                    "create control directory",
                    error,
                )
            })?;
        command.env(CONTROL_DIRECTORY_ENV, directory.path());
        Ok(Self { directory })
    }

    /// Drains all atomically published events belonging to the direct child.
    pub(crate) fn drain(&self, child_id: u32) -> VmRuntimeResult<Vec<VmSealedShardImage>> {
        drain_directory(self.directory.path(), child_id)
    }
}

/// Claims an attached channel for the direct persistent child before it spawns helpers.
pub(crate) fn mark_current_process_owner() -> VmRuntimeResult<()> {
    if std::env::var_os(CONTROL_DIRECTORY_ENV).is_none() {
        return Ok(());
    }
    std::env::set_var(CONTROL_OWNER_PID_ENV, std::process::id().to_string());
    Ok(())
}

/// Publishes child-verified admission evidence when a persistent parent is attached.
pub(crate) fn publish_admission(image: &VmSealedShardImage) -> VmRuntimeResult<()> {
    let Some(directory) = std::env::var_os(CONTROL_DIRECTORY_ENV) else {
        return Ok(());
    };
    let directory = PathBuf::from(directory);
    if !directory.is_absolute() {
        return Err(control_error(format!(
            "{CONTROL_DIRECTORY_ENV} must be absolute"
        )));
    }
    let process_id = std::process::id();
    let owner = std::env::var(CONTROL_OWNER_PID_ENV)
        .map_err(|_| control_error("persistent child did not claim its control channel"))?
        .parse::<u32>()
        .map_err(|_| control_error("control owner process ID is invalid"))?;
    if owner != process_id {
        return Ok(());
    }
    publish_to(&directory, process_id, image)
}

fn publish_to(
    directory: &Path,
    process_id: u32,
    image: &VmSealedShardImage,
) -> VmRuntimeResult<()> {
    let metadata = fs::metadata(directory).map_err(|error| {
        VmRuntimeError::sourced(
            "execution_shard.control",
            "inspect control directory",
            error,
        )
    })?;
    if !metadata.is_dir() {
        return Err(control_error("control path is not a directory"));
    }
    let sequence = NEXT_EVENT_SEQUENCE
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
            value.checked_add(1)
        })
        .map_err(|_| control_error("admission event sequence exhausted"))?;
    let body = encode_event(process_id, image)?;
    let final_name = format!("{process_id:010}-{sequence:020}{EVENT_SUFFIX}");
    let temporary_name = format!(".{process_id:010}-{sequence:020}.tmp");
    let temporary_path = directory.join(temporary_name);
    let final_path = directory.join(final_name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options.open(&temporary_path).map_err(|error| {
        VmRuntimeError::sourced("execution_shard.control", "create admission event", error)
    })?;
    let result = output
        .write_all(&body)
        .and_then(|()| output.sync_all())
        .and_then(|()| fs::rename(&temporary_path, &final_path));
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary_path);
        return Err(VmRuntimeError::sourced(
            "execution_shard.control",
            "publish admission event",
            error,
        ));
    }
    Ok(())
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
fn drain_directory(directory: &Path, child_id: u32) -> VmRuntimeResult<Vec<VmSealedShardImage>> {
    let expected_prefix = format!("{child_id:010}-");
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| {
        VmRuntimeError::sourced("execution_shard.control", "read control directory", error)
    })? {
        let entry = entry.map_err(|error| {
            VmRuntimeError::sourced("execution_shard.control", "read control entry", error)
        })?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(control_error("control event name is not UTF-8"));
        };
        if name.starts_with('.') {
            continue;
        }
        if !name.starts_with(&expected_prefix) || !name.ends_with(EVENT_SUFFIX) {
            return Err(control_error(format!("unexpected control event {name:?}")));
        }
        let file_type = entry.file_type().map_err(|error| {
            VmRuntimeError::sourced("execution_shard.control", "inspect control event", error)
        })?;
        if !file_type.is_file() || file_type.is_symlink() {
            return Err(control_error(format!(
                "control event {name:?} is not a regular file"
            )));
        }
        paths.push(entry.path());
    }
    paths.sort_unstable();
    paths
        .into_iter()
        .map(|path| read_event(&path, child_id))
        .collect()
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
fn read_event(path: &Path, child_id: u32) -> VmRuntimeResult<VmSealedShardImage> {
    let mut input = File::open(path).map_err(|error| {
        VmRuntimeError::sourced("execution_shard.control", "open admission event", error)
    })?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut input)
        .take((MAX_EVENT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            VmRuntimeError::sourced("execution_shard.control", "read admission event", error)
        })?;
    if bytes.len() > MAX_EVENT_BYTES {
        return Err(control_error(format!(
            "admission event exceeds {MAX_EVENT_BYTES} bytes"
        )));
    }
    let image = decode_event(&bytes, child_id)?;
    fs::remove_file(path).map_err(|error| {
        VmRuntimeError::sourced("execution_shard.control", "retire admission event", error)
    })?;
    Ok(image)
}

fn encode_event(process_id: u32, image: &VmSealedShardImage) -> VmRuntimeResult<Vec<u8>> {
    let identity = image.identity().as_bytes();
    if identity.len() > MAX_IDENTITY_BYTES {
        return Err(control_error(format!(
            "image identity exceeds {MAX_IDENTITY_BYTES} bytes"
        )));
    }
    if image.continuation_ids().len() > MAX_CONTINUATIONS {
        return Err(control_error(format!(
            "continuation count exceeds {MAX_CONTINUATIONS}"
        )));
    }
    let mut output = Vec::with_capacity(
        EVENT_MAGIC.len()
            + 2
            + 4
            + 4
            + identity.len()
            + 32
            + 4
            + image.continuation_ids().len() * 8,
    );
    output.extend_from_slice(EVENT_MAGIC);
    output.extend_from_slice(&VM_EXECUTION_SHARD_PROTOCOL_VERSION.to_le_bytes());
    output.extend_from_slice(&process_id.to_le_bytes());
    output.extend_from_slice(&(identity.len() as u32).to_le_bytes());
    output.extend_from_slice(identity);
    output.extend_from_slice(image.descriptor_digest());
    output.extend_from_slice(&(image.continuation_ids().len() as u32).to_le_bytes());
    for continuation in image.continuation_ids() {
        output.extend_from_slice(&continuation.to_le_bytes());
    }
    if output.len() > MAX_EVENT_BYTES {
        return Err(control_error(format!(
            "admission event exceeds {MAX_EVENT_BYTES} bytes"
        )));
    }
    Ok(output)
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
fn decode_event(bytes: &[u8], child_id: u32) -> VmRuntimeResult<VmSealedShardImage> {
    let mut input = EventDecoder::new(bytes);
    if input.take(EVENT_MAGIC.len())? != EVENT_MAGIC {
        return Err(control_error("invalid admission event magic"));
    }
    let version = input.u16()?;
    if version != VM_EXECUTION_SHARD_PROTOCOL_VERSION {
        return Err(control_error(format!(
            "admission event version {version} does not match {VM_EXECUTION_SHARD_PROTOCOL_VERSION}"
        )));
    }
    let actual_child = input.u32()?;
    if actual_child != child_id {
        return Err(control_error(format!(
            "admission event belongs to child {actual_child}, expected {child_id}"
        )));
    }
    let identity_length = input.u32()? as usize;
    if identity_length > MAX_IDENTITY_BYTES {
        return Err(control_error(format!(
            "image identity exceeds {MAX_IDENTITY_BYTES} bytes"
        )));
    }
    let identity = std::str::from_utf8(input.take(identity_length)?)
        .map_err(|_| control_error("image identity is not UTF-8"))?;
    let digest: [u8; 32] = input
        .take(32)?
        .try_into()
        .expect("decoder returned an exact digest");
    let continuation_count = input.u32()? as usize;
    if continuation_count > MAX_CONTINUATIONS {
        return Err(control_error(format!(
            "continuation count exceeds {MAX_CONTINUATIONS}"
        )));
    }
    let mut continuations = Vec::with_capacity(continuation_count);
    for _ in 0..continuation_count {
        continuations.push(input.u64()?);
    }
    input.finish()?;
    VmSealedShardImage::new(identity, digest)
        .map(|image| image.with_continuations(continuations))
        .map_err(|error| control_error(format!("invalid sealed image evidence: {error:?}")))
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
struct EventDecoder<'a> {
    bytes: &'a [u8],
    position: usize,
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
impl<'a> EventDecoder<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn take(&mut self, length: usize) -> VmRuntimeResult<&'a [u8]> {
        let end = self
            .position
            .checked_add(length)
            .ok_or_else(|| control_error("admission event length overflow"))?;
        let value = self
            .bytes
            .get(self.position..end)
            .ok_or_else(|| control_error("truncated admission event"))?;
        self.position = end;
        Ok(value)
    }

    fn u16(&mut self) -> VmRuntimeResult<u16> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("two bytes"),
        ))
    }

    fn u32(&mut self) -> VmRuntimeResult<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn u64(&mut self) -> VmRuntimeResult<u64> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    fn finish(&self) -> VmRuntimeResult<()> {
        if self.position == self.bytes.len() {
            Ok(())
        } else {
            Err(control_error("trailing admission event bytes"))
        }
    }
}

fn control_error(message: impl std::fmt::Display) -> VmRuntimeError {
    format!("error[execution_shard.control]: {message}").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(identity: &str, digest: u8, continuations: Vec<u64>) -> VmSealedShardImage {
        VmSealedShardImage::new(identity, [digest; 32])
            .unwrap()
            .with_continuations(continuations)
    }

    #[test]
    fn persistent_admission_events_are_bounded_and_ordered() {
        let directory = tempfile::tempdir().unwrap();
        let child_id = 41;
        let first = image("first", 1, vec![7, 3]);
        let second = image("second", 2, vec![11]);
        publish_to(directory.path(), child_id, &first).unwrap();
        publish_to(directory.path(), child_id, &second).unwrap();

        assert_eq!(
            drain_directory(directory.path(), child_id).unwrap(),
            vec![first, second]
        );
        assert!(drain_directory(directory.path(), child_id)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn persistent_admission_rejects_foreign_children_and_trailing_bytes() {
        let encoded = encode_event(7, &image("image", 3, Vec::new())).unwrap();
        assert!(decode_event(&encoded, 8)
            .unwrap_err()
            .contains("belongs to child"));
        let mut trailing = encoded;
        trailing.push(0);
        assert!(decode_event(&trailing, 7).unwrap_err().contains("trailing"));
    }

    #[test]
    fn event_names_are_closed_to_regular_direct_child_files() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join(OsStr::new("unexpected")), b"event").unwrap();
        assert!(drain_directory(directory.path(), 1)
            .unwrap_err()
            .contains("unexpected control event"));
    }
}
