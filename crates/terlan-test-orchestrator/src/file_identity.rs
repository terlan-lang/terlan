//! Shared bounded, cancellation-aware reads for source and executable identities.

use crate::{process_failure, PhaseFailure};
use sha2::{Digest, Sha256};
use std::fs::{self, File, Metadata};
use std::io::Read;
use std::path::Path;
use std::time::Instant;
use terlan_process_owner::ProcessControl;

struct ReadBounds<'a> {
    budget: u64,
    control: ProcessControl<'a>,
    started: Instant,
}

/// Hashes file size, permissions, and bytes under one execution deadline.
pub(super) fn hash_file(
    path: &Path,
    digest: &mut Sha256,
    budget: u64,
    control: ProcessControl<'_>,
    started: Instant,
) -> Result<u64, PhaseFailure> {
    visit_file(
        path,
        digest,
        None,
        ReadBounds {
            budget,
            control,
            started,
        },
        true,
        |_| {},
    )
}

/// Feeds identical guarded file metadata and bytes into two scoped identities.
pub(super) fn hash_file_pair(
    path: &Path,
    first: &mut Sha256,
    second: &mut Sha256,
    budget: u64,
    control: ProcessControl<'_>,
    started: Instant,
) -> Result<u64, PhaseFailure> {
    visit_file(
        path,
        first,
        Some(second),
        ReadBounds {
            budget,
            control,
            started,
        },
        true,
        |_| {},
    )
}

/// Hashes only content bytes through the same guarded reader, without retaining a copy.
pub(super) fn hash_file_contents(
    path: &Path,
    digest: &mut Sha256,
    budget: u64,
    control: ProcessControl<'_>,
    started: Instant,
) -> Result<u64, PhaseFailure> {
    visit_file(
        path,
        digest,
        None,
        ReadBounds {
            budget,
            control,
            started,
        },
        false,
        |_| {},
    )
}

/// Retains exactly the bytes hashed in one bounded read, avoiding a second open.
pub(super) fn read_hashed_file(
    path: &Path,
    digest: &mut Sha256,
    budget: u64,
    control: ProcessControl<'_>,
    started: Instant,
) -> Result<Vec<u8>, PhaseFailure> {
    let mut bytes = Vec::new();
    visit_file(
        path,
        digest,
        None,
        ReadBounds {
            budget,
            control,
            started,
        },
        true,
        |chunk| {
            bytes.extend_from_slice(chunk);
        },
    )?;
    Ok(bytes)
}

fn visit_file(
    path: &Path,
    digest: &mut Sha256,
    mut second_digest: Option<&mut Sha256>,
    bounds: ReadBounds<'_>,
    include_metadata: bool,
    mut consume: impl FnMut(&[u8]),
) -> Result<u64, PhaseFailure> {
    bounds
        .control
        .check(bounds.started)
        .map_err(process_failure)?;
    let mut file = regular_file(path)?;
    let before = file.metadata().map_err(|error| path_failure(path, error))?;
    if before.len() > bounds.budget {
        return Err(failure(format!(
            "input exceeds its byte budget: {} has {} bytes, limit {}",
            path.display(),
            before.len(),
            bounds.budget
        )));
    }
    if include_metadata {
        field(digest, &before.len().to_le_bytes());
        if let Some(second) = second_digest.as_deref_mut() {
            field(second, &before.len().to_le_bytes());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            field(digest, &before.mode().to_le_bytes());
            if let Some(second) = second_digest.as_deref_mut() {
                field(second, &before.mode().to_le_bytes());
            }
        }
        #[cfg(not(unix))]
        {
            let readonly = [u8::from(before.permissions().readonly())];
            field(digest, &readonly);
            if let Some(second) = second_digest.as_deref_mut() {
                field(second, &readonly);
            }
        }
    }
    let mut read = 0;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        bounds
            .control
            .check(bounds.started)
            .map_err(process_failure)?;
        let count = file
            .read(&mut buffer)
            .map_err(|error| path_failure(path, error))?;
        if count == 0 {
            break;
        }
        read += count as u64;
        if read > before.len() {
            return Err(path_failure(path, "input grew while being hashed"));
        }
        digest.update(&buffer[..count]);
        if let Some(second) = second_digest.as_deref_mut() {
            second.update(&buffer[..count]);
        }
        consume(&buffer[..count]);
    }
    if read != before.len()
        || !same_file(
            &before,
            &file.metadata().map_err(|error| path_failure(path, error))?,
        )
        || !same_file(
            &before,
            &fs::metadata(path).map_err(|error| path_failure(path, error))?,
        )
    {
        return Err(path_failure(path, "input changed while being hashed"));
    }
    Ok(read)
}

fn regular_file(path: &Path) -> Result<File, PhaseFailure> {
    if !fs::symlink_metadata(path)
        .map_err(|error| path_failure(path, error))?
        .is_file()
    {
        return Err(path_failure(path, "input is not a regular file"));
    }
    // NONBLOCK prevents a concurrently substituted FIFO from hanging open.
    #[cfg(unix)]
    let file = File::from(
        rustix::fs::open(
            path,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::NONBLOCK
                | rustix::fs::OFlags::CLOEXEC
                | rustix::fs::OFlags::NOFOLLOW,
            rustix::fs::Mode::empty(),
        )
        .map_err(|error| path_failure(path, error))?,
    );
    #[cfg(not(unix))]
    let file = File::open(path).map_err(|error| path_failure(path, error))?;
    if !file
        .metadata()
        .map_err(|error| path_failure(path, error))?
        .is_file()
    {
        return Err(failure("opened input is not regular"));
    }
    Ok(file)
}

fn path_failure(path: &Path, error: impl ToString) -> PhaseFailure {
    failure(format!("{}: {}", path.display(), error.to_string()))
}

/// Detects replacement and metadata changes around a bounded byte read.
pub(super) fn same_file(left: &Metadata, right: &Metadata) -> bool {
    let same = left.len() == right.len()
        && left.modified().ok() == right.modified().ok()
        && left.file_type() == right.file_type();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        same && (
            left.dev(),
            left.ino(),
            left.mode(),
            left.ctime(),
            left.ctime_nsec(),
        ) == (
            right.dev(),
            right.ino(),
            right.mode(),
            right.ctime(),
            right.ctime_nsec(),
        )
    }
    #[cfg(not(unix))]
    {
        same && left.permissions().readonly() == right.permissions().readonly()
    }
}

/// Prefixes variable-length identity fields to prevent ambiguous concatenation.
pub(super) fn field(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

/// Encodes the pinned SHA-2 implementation's digest without an extra dependency.
pub(super) fn hex(digest: Sha256) -> String {
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn failure(detail: impl ToString) -> PhaseFailure {
    PhaseFailure {
        outcome: "input-identity-failed",
        detail: detail.to_string(),
    }
}

#[cfg(test)]
#[path = "file_identity_test.rs"]
mod tests;
