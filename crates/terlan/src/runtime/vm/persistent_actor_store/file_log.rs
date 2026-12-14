//! Stage a complete replacement beside the store and publish it by rename.
use super::*;
use std::fs;
use std::io::{BufWriter, Read, Write};
use std::path::Path;

impl VmFileBackedPersistentActorStore {
    pub(super) fn load_file_backed_log(&mut self) -> Result<(), String> {
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(self.file_error("open", err)),
        };
        let mut text = String::new();
        file.take(self.maximum_bytes.saturating_add(1))
            .read_to_string(&mut text)
            .map_err(|err| self.file_error("read", err))?;
        if text.len() as u64 > self.maximum_bytes {
            return Err(self.size_error());
        }
        for (line_index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let record = parse_file_backed_record(line).map_err(|err| {
                format!(
                    "error[vm_persistent_actor]: persistent actor file-backed log is corrupt at line {}: {err}",
                    line_index + 1
                )
            })?;
            match record {
                FileBackedRecord::Snapshot(snapshot) => match self.inner.store_snapshot(snapshot) {
                    VmPersistentActorStoreOutcome::SnapshotStored(_) => {}
                    outcome => {
                        return Err(format!(
                            "error[vm_persistent_actor]: persistent actor file-backed log replay rejected snapshot at line {}: {outcome:?}",
                            line_index + 1
                        ));
                    }
                },
                FileBackedRecord::Event(event) => match self.inner.append_event(event) {
                    VmPersistentActorStoreOutcome::EventAppended(_)
                    | VmPersistentActorStoreOutcome::Replayed(_) => {}
                    outcome => {
                        return Err(format!(
                            "error[vm_persistent_actor]: persistent actor file-backed log replay rejected event at line {}: {outcome:?}",
                            line_index + 1
                        ));
                    }
                },
            }
        }
        Ok(())
    }

    /// The caller can roll back its tentative in-memory change until rename.
    pub(super) fn persist_file_backed_log(&self) -> Result<(), String> {
        let parent = self.directory();
        fs::create_dir_all(parent).map_err(|err| self.file_error("create directory for", err))?;
        let mut staged = tempfile::NamedTempFile::new_in(parent)
            .map_err(|err| self.file_error("create staging file for", err))?;
        let mut output = BufWriter::new(staged.as_file_mut());
        let mut remaining = self.maximum_bytes;
        let mut write_record = |record: String| -> Result<(), String> {
            remaining = remaining
                .checked_sub(record.len() as u64)
                .and_then(|bytes| bytes.checked_sub(1))
                .ok_or_else(|| self.size_error())?;
            writeln!(output, "{record}").map_err(|err| self.file_error("write", err))
        };
        // The loader applies normal admission checks in file order. Preserve
        // history before its checkpoint and replay only the uncovered suffix.
        for (id, snapshot) in &self.inner.snapshots {
            if let Some(events) = self.inner.events.get(id) {
                for (_, event) in events.range(..=snapshot.last_event_sequence) {
                    write_record(encode_event_record(event)?)?;
                }
            }
            write_record(encode_snapshot_record(snapshot)?)?;
        }
        for (id, events) in &self.inner.events {
            let start = self
                .inner
                .snapshots
                .get(id)
                .map_or(Unbounded, |snapshot| Excluded(snapshot.last_event_sequence));
            for (_, event) in events.range((start, Unbounded)) {
                write_record(encode_event_record(event)?)?;
            }
        }

        output
            .flush()
            .map_err(|err| self.file_error("flush", err))?;
        drop(output);
        staged
            .as_file()
            .sync_all()
            .map_err(|err| self.file_error("sync", err))?;
        staged
            .persist(&self.path)
            .map_err(|err| self.file_error("publish", err.error))?;
        Ok(())
    }

    /// After rename the new file is visible. A directory sync failure changes
    /// the durability guarantee, but cannot undo the published generation.
    pub(super) fn sync_publication(&self) -> Result<(), String> {
        #[cfg(unix)]
        fs::File::open(self.directory())
            .and_then(|directory| directory.sync_all())
            .map_err(|err| self.file_error("sync directory after publishing", err))?;
        Ok(())
    }

    fn directory(&self) -> &Path {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    }

    fn size_error(&self) -> String {
        format!(
            "error[vm_persistent_actor]: store exceeds {} bytes",
            self.maximum_bytes
        )
    }

    fn file_error(&self, operation: &str, error: std::io::Error) -> String {
        format!(
            "error[vm_persistent_actor]: failed to {operation} file-backed store `{}`: {error}",
            self.path.display()
        )
    }
}
