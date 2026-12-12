use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// Invalid adapter module identity or filesystem failure while initializing a project.
#[derive(Debug)]
pub enum InitializeAdapterError {
    InvalidModule(String),
    Io(String),
}

/// Creates a project entry point for a package's command runner without replacing user code.
/// The project is responsible for pinning and fetching the module's provider.
pub fn initialize_adapter(project: &Path, module: &str) -> Result<PathBuf, InitializeAdapterError> {
    let valid = module.split('.').all(|part| {
        let mut bytes = part.bytes();
        bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    });
    if !valid {
        return Err(InitializeAdapterError::InvalidModule(
            "adapter must be a dotted Terlan module name, such as postgres.Commands".into(),
        ));
    }
    if !project.join("terlan.toml").is_file() {
        return Err(InitializeAdapterError::Io(format!(
            "{}: expected an existing Terlan project with terlan.toml; pin and fetch the adapter package first",
            project.display()
        )));
    }
    let scripts = project.join("scripts");
    fs::create_dir_all(&scripts).map_err(|error| {
        InitializeAdapterError::Io(format!(
            "{}: cannot create scripts directory: {error}",
            scripts.display()
        ))
    })?;
    let path = scripts.join("Migrate.terls");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| {
            InitializeAdapterError::Io(format!(
                "{}: cannot create adapter script (existing scripts are preserved): {error}",
                path.display()
            ))
        })?;
    let source = format!("#!/usr/bin/env -S terlc run\nimport {module}.run.\n\nassert(run()).\n");
    if let Err(error) = file.write_all(source.as_bytes()) {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(InitializeAdapterError::Io(format!(
            "{}: cannot write adapter script: {error}",
            path.display()
        )));
    }
    Ok(path)
}
