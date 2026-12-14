//! Per-run sibling directories keep writes off live paths until closeout.

use rustix::fs::{renameat_with, RenameFlags, CWD};
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) struct Destination {
    pub(super) pending: PathBuf,
    live: PathBuf,
}

impl Destination {
    pub(super) fn new(path: &Path, label: &str) -> io::Result<Self> {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("missing destination name"))?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let parent = parent.canonicalize()?;
        let live = parent.join(name);
        if live.try_exists()? && (!live.is_dir() || live.is_symlink()) {
            return Err(io::Error::other("expected a real destination directory"));
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let pending = parent.join(format!(".self-host-{label}.{}.{nonce}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&pending)?;
        Ok(Self { pending, live })
    }

    pub(super) fn check_separate(&self, other: &Self) -> io::Result<()> {
        if self.live.starts_with(&other.live) || other.live.starts_with(&self.live) {
            return Err(io::Error::other("stage and cache paths must be separate"));
        }
        Ok(())
    }

    fn exchange(&self) -> io::Result<()> {
        renameat_with(CWD, &self.pending, CWD, &self.live, RenameFlags::EXCHANGE)?;
        Ok(())
    }

    fn install(&self) -> io::Result<bool> {
        if self.live.try_exists()? {
            self.exchange()?;
            Ok(true)
        } else {
            renameat_with(CWD, &self.pending, CWD, &self.live, RenameFlags::NOREPLACE)?;
            Ok(false)
        }
    }

    pub(super) fn publish_with(&self, cache: &Self) -> io::Result<()> {
        if !self.pending.join("stage.manifest").is_file()
            || !cache.pending.join("current-compiler.sha256").is_file()
        {
            return Err(io::Error::other("incomplete self-host transaction"));
        }
        let previous = cache.install()?;
        if let Err(error) = self.install() {
            if previous {
                cache.exchange()?;
            } else {
                fs::rename(&cache.live, &cache.pending)?;
            }
            return Err(error);
        }
        Ok(())
    }
}

impl Drop for Destination {
    fn drop(&mut self) {
        if self.pending.exists() {
            if let Err(error) = fs::remove_dir_all(&self.pending) {
                eprintln!("cannot retire {}: {error}", self.pending.display());
            }
        }
    }
}
