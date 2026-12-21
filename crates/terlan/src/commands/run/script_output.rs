//! A script must own its launch image until the child has finished reading it.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use super::{find_native_image_for_source, CliState};

/// Shared VM output cleanup can run between compilation and VM startup.
/// Keep the image and its package metadata together for the entire invocation.
pub(super) struct ScriptOutput {
    directory: tempfile::TempDir,
    public_vm: PathBuf,
}

impl ScriptOutput {
    pub(super) fn prepare(state: &mut CliState) -> io::Result<Self> {
        fs::create_dir_all(&state.out_dir)?;
        let directory = tempfile::Builder::new()
            .prefix(".script-")
            .tempdir_in(&state.out_dir)?;
        let public_vm = state.out_dir.join("vm");
        state
            .cache_dir
            .get_or_insert_with(|| state.out_dir.join(".terlan"));
        state.out_dir = directory.path().to_owned();
        Ok(Self {
            directory,
            public_vm,
        })
    }

    /// Preserve the public image consumed by tooling such as the hook planner.
    /// Never execute that copy, since a concurrent build may replace it.
    pub(super) fn publish(
        &self,
        source: &Path,
        format: crate::DiagnosticFormat,
    ) -> Result<(), String> {
        let image = find_native_image_for_source(self.directory.path(), source, format)?;
        self.publish_image(&image).map_err(|error| {
            format!(
                "failed to publish script image {}: {error}",
                image.display()
            )
        })
    }

    fn publish_image(&self, image: &Path) -> io::Result<()> {
        let name = image
            .file_name()
            .ok_or_else(|| io::Error::other("missing image filename"))?;
        fs::create_dir_all(&self.public_vm)?;
        let mut staged = tempfile::NamedTempFile::new_in(&self.public_vm)?;
        io::copy(&mut fs::File::open(image)?, &mut staged)?;
        staged.persist(self.public_vm.join(name))?;
        Ok(())
    }
}
