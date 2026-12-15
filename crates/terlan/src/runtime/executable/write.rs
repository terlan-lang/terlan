//! Streaming executable payload emission; native code is already compiled.

use std::fs::OpenOptions;
use std::io::Write;

use super::*;

/// Track the digest of the stored representation separately from the
/// original resource digest. Neither representation needs to fit in memory.
struct Payload<'a> {
    output: &'a mut File,
    digest: Sha256,
}

impl Write for Payload<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.output.write(bytes)?;
        self.digest.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}

impl Payload<'_> {
    fn store(
        &mut self,
        input: &mut File,
        size: u64,
        allowance: &mut u64,
    ) -> Result<(u64, Option<u64>, [u8; 32]), String> {
        if (65_536..=*allowance).contains(&size) {
            let start = self.output.stream_position().map_err(io_error)?;
            let previous = self.digest.clone();
            let mut encoder = zstd::stream::write::Encoder::new(&mut *self, 3).map_err(io_error)?;
            encoder.window_log(WINDOW_LOG).map_err(io_error)?;
            let hash = copy_resource(input, &mut encoder, size)?;
            encoder.finish().map_err(io_error)?;
            let stored = self.output.stream_position().map_err(io_error)? - start;
            if stored + 64 < size {
                *allowance -= size;
                return Ok((stored, Some(size), hash));
            }
            // Discard the attempted frame, including its contribution to the checksum.
            self.output.set_len(start).map_err(io_error)?;
            self.output.seek(SeekFrom::Start(start)).map_err(io_error)?;
            self.digest = previous;
            input.rewind().map_err(io_error)?;
        }
        Ok((size, None, copy_resource(input, self, size)?))
    }
}

/// Appends resources and a bounded descriptor to a private runtime copy.
pub(crate) fn append_application(
    runtime_copy: &Path,
    entry: ApplicationEntry,
    sources: &[(String, PathBuf)],
    environment: Vec<ArtifactEnvironment>,
) -> Result<(), String> {
    if is_application(runtime_copy)? {
        return Err(error("runtime", "expected a bare application runtime"));
    }
    let mut output = OpenOptions::new()
        .write(true)
        .open(runtime_copy)
        .map_err(io_error)?;
    output.seek(SeekFrom::End(0)).map_err(io_error)?;
    let mut payload = Payload {
        output: &mut output,
        digest: Sha256::new(),
    };
    let mut allowance = MAX_EXPANDED_BYTES;
    let mut files = Vec::new();
    let mut payload_len = 0_u64;
    for (path, source) in sources {
        validate_path(path)?;
        let metadata = std::fs::symlink_metadata(source).map_err(io_error)?;
        if !metadata.file_type().is_file() {
            return Err(error(
                "resource",
                "embedded resources must be regular files",
            ));
        }
        let mut input = File::open(source).map_err(io_error)?;
        let size = input.metadata().map_err(io_error)?.len();
        let (length, zstd_decoded_length, sha256) =
            payload.store(&mut input, size, &mut allowance)?;
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let executable = false;
        files.push(Resource {
            path: path.clone(),
            offset: payload_len,
            length,
            zstd_decoded_length,
            sha256,
            executable,
        });
        payload_len = payload_len
            .checked_add(length)
            .ok_or_else(|| error("bounds", "application size overflow"))?;
    }
    let manifest = Manifest {
        entry,
        files,
        environment,
    };
    finish_payload(payload.output, &manifest, payload_len, payload.digest)?;
    output.sync_all().map_err(io_error)
}
