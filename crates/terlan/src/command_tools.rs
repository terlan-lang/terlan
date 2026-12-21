//! Capture native command inputs once. Publishing a new toolchain by rename
//! must only affect commands admitted after publication.

use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, Weak};
use tempfile::TempDir;

static ACTIVE: OnceLock<Weak<Generation>> = OnceLock::new();

/// Only the CLI owns a generation. Library clients and standalone VMs keep
/// their own discovery rules. A weak reference lets the command reclaim all
/// private names after the last shard has exited.
pub(crate) struct Generation {
    runner: Program,
    package_runner: Option<Program>,
    worker: Program,
    linker: OnceLock<Result<(Program, bool), String>>,
}

struct Program {
    executable: Tool,
    sibling: Option<Tool>,
    directory: OnceLock<io::Result<TempDir>>,
}

struct Tool {
    path: PathBuf,
    file: io::Result<File>,
}

impl Tool {
    fn open(path: PathBuf) -> Self {
        let path = path.canonicalize().unwrap_or(path);
        let file = if path.is_file() {
            File::open(&path)
        } else {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "expected a regular file",
            ))
        };
        Self { path, file }
    }

    fn publish(&self, destination: &Path) -> io::Result<()> {
        let file = self.file.as_ref().map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", self.path.display()))
        })?;
        let original = file.metadata()?;
        // A hard link changes the shared tool's ctime while another command
        // may be verifying it. Clone or copy the already admitted handle into
        // a private inode, even when both paths are on the same filesystem.
        let mut output = File::create_new(destination)?;
        #[cfg(target_os = "linux")]
        let cloned = rustix::fs::ioctl_ficlone(&output, file).is_ok();
        #[cfg(not(target_os = "linux"))]
        let cloned = false;
        if !cloned {
            io::copy(&mut file.take(original.len()), &mut output)?;
        }
        let after = file.metadata()?;
        if output.metadata()?.len() != original.len()
            || after.len() != original.len()
            || after.modified().ok() != original.modified().ok()
            || after.permissions() != original.permissions()
        {
            return Err(io::Error::other("tool changed during publication"));
        }
        output.set_permissions(original.permissions())
    }
}

/// Preserve the existing search bounds. Packaging also checks the parent
/// of the bin directory, serve checks at most three ancestor directories.
fn companion(compiler: &Path, name: &str, levels: usize) -> PathBuf {
    let name = binary(name);
    compiler
        .ancestors()
        .skip(1)
        .take(levels)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| compiler.with_file_name(name))
}

fn binary(name: &str) -> String {
    format!("{name}{}", env::consts::EXE_SUFFIX)
}

impl Program {
    fn open(path: PathBuf) -> Self {
        Self {
            executable: Tool::open(path),
            sibling: None,
            directory: OnceLock::new(),
        }
    }

    fn path(&self) -> io::Result<PathBuf> {
        let name = self
            .executable
            .path
            .file_name()
            .ok_or_else(|| io::Error::other("missing tool name"))?;
        let directory = self
            .directory
            .get_or_init(|| {
                let directory = tempfile::Builder::new()
                    .prefix("terlan-command-")
                    .tempdir()?;
                self.executable.publish(&directory.path().join(name))?;
                if let Some(worker) = &self.sibling {
                    worker.publish(&directory.path().join(binary("terlan-native-worker")))?;
                }
                Ok(directory)
            })
            .as_ref()
            .map_err(|error| io::Error::new(error.kind(), error.to_string()))?;
        Ok(directory.path().join(name))
    }
}

fn open_linker() -> Result<(Program, bool), String> {
    crate::commands::build::vm_artifact::native_image::linker::selected_linker()
        .map(|(path, bundled)| (Program::open(path), bundled))
}

/// The kernel has already followed the public selector by the time the
/// compiler starts. Derive the installation from that executable, never
/// by resolving "current" again.
#[cfg(unix)]
pub(crate) fn installation(compiler: &Path) -> Option<(&Path, &Path)> {
    let generation = compiler.parent()?;
    let store = generation.parent()?;
    (store.file_name()? == ".terlan-generations"
        && generation.file_name()?.to_str()?.starts_with("g.")
        && generation.join("share-path").is_file())
    .then_some((store.parent()?, generation))
}

/// Compare only the store above the moving selector. The installation
/// directory may itself have been reached through a symlink.
#[cfg(unix)]
fn names_public_tool(path: &Path, store: &Path, name: &str) -> bool {
    let suffix = Path::new("current").join(name);
    path.ends_with(&suffix)
        && path
            .ancestors()
            .nth(suffix.components().count())
            .is_some_and(|parent| {
                parent == store
                    || parent
                        .canonicalize()
                        .is_ok_and(|resolved| resolved == store)
            })
}

/// Launchers commonly supply the same public paths explicitly. Rebind
/// exactly those aliases before creating any threads so recursive compiler
/// commands inherit the original generation too. Leave independent tools alone.
#[cfg(unix)]
fn pin_public_aliases(compiler: &Path) {
    let Some((_, generation)) = installation(compiler) else {
        return;
    };
    let store = generation
        .parent()
        .expect("installation has a generation store");
    for (variable, name) in [
        ("TERLC", "terlc"),
        ("TERLAN_COMPILER", "terlc"),
        ("TERLAN_VM_RUNNER", "terlan-vm"),
        ("TERLAN_NATIVE_WORKER", "terlan-native-worker"),
        ("TERLAN_STDLIB_ROOT", "share/terlan/std"),
    ] {
        let Some(configured) = env::var_os(variable).map(PathBuf::from) else {
            continue;
        };
        if configured.is_absolute()
            && (names_public_tool(&configured, store, name)
                || configured.read_link().is_ok_and(|target| {
                    names_public_tool(&configured.with_file_name(target), store, name)
                }))
        {
            env::set_var(variable, generation.join(name));
        }
    }
}

pub(crate) fn capture() -> io::Result<Arc<Generation>> {
    let compiler = env::current_exe()?;
    #[cfg(unix)]
    pin_public_aliases(&compiler);
    let mut runner = Program::open(
        env::var_os("TERLAN_VM_RUNNER")
            .map(PathBuf::from)
            .unwrap_or_else(|| compiler.with_file_name(binary("terlan-vm"))),
    );
    // The VM only grants authority to its own sibling. A configured serve
    // worker must never take that sibling's place.
    let sibling = runner
        .executable
        .path
        .with_file_name(binary("terlan-native-worker"));
    if sibling.is_file() {
        runner.sibling = Some(Tool::open(sibling));
    }
    let package_runner =
        if env::var_os("TERLAN_VM_RUNNER").is_none() && runner.executable.file.is_err() {
            Some(Program::open(companion(&compiler, "terlan-vm", 2)))
        } else {
            None
        };
    let worker = Program::open(
        env::var_os("TERLAN_NATIVE_WORKER")
            .map(PathBuf::from)
            .unwrap_or_else(|| companion(&compiler, "terlan-native-worker", 3)),
    );
    // Discovering the bundled Windows linker runs rustc. Do not start a
    // subprocess for commands which never link an image.
    let linker = OnceLock::new();
    if !cfg!(windows) || env::var_os("TERLAN_NATIVE_LINKER").is_some() {
        let _ = linker.get_or_init(open_linker);
    }
    let generation = Arc::new(Generation {
        runner,
        package_runner,
        worker,
        linker,
    });
    ACTIVE
        .set(Arc::downgrade(&generation))
        .map_err(|_| io::Error::other("toolchain already captured"))?;
    Ok(generation)
}

pub(crate) fn runner() -> Option<io::Result<PathBuf>> {
    Some(ACTIVE.get()?.upgrade()?.runner.path())
}

pub(crate) fn package_runner() -> Option<io::Result<PathBuf>> {
    let generation = ACTIVE.get()?.upgrade()?;
    Some(
        generation
            .package_runner
            .as_ref()
            .unwrap_or(&generation.runner)
            .path(),
    )
}

pub(crate) fn worker() -> Option<io::Result<PathBuf>> {
    Some(ACTIVE.get()?.upgrade()?.worker.path())
}

pub(crate) fn linker() -> Option<Result<(PathBuf, bool), String>> {
    let generation = ACTIVE.get()?.upgrade()?;
    Some(match generation.linker.get_or_init(open_linker) {
        Ok((linker, bundled)) => linker
            .path()
            .map(|path| (path, *bundled))
            .map_err(|error| format!("error[tvm.cache.linker_identity]: {error}")),
        Err(error) => Err(error.clone()),
    })
}
