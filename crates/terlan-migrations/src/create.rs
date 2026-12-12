use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use time::{format_description, OffsetDateTime};

/// Failure to validate a migration name or create its timestamped SQL file.
#[derive(Debug)]
pub enum CreateMigrationError {
    InvalidName(String),
    Io(String),
}

/// Creates a timestamped migration without replacing an existing file.
pub fn create_migration(directory: &Path, name: &str) -> Result<PathBuf, CreateMigrationError> {
    let format =
        format_description::parse_borrowed::<2>("[year][month][day][hour][minute][second]")
            .map_err(|error| CreateMigrationError::Io(error.to_string()))?;
    let timestamp = OffsetDateTime::now_utc()
        .format(&format)
        .map_err(|error| CreateMigrationError::Io(error.to_string()))?;
    let file_name = format!("{timestamp}_{name}.sql");
    crate::parse_migration_file_name(&file_name).map_err(|error| {
        CreateMigrationError::InvalidName(format!(
            "invalid migration name `{name}`: {}",
            error.message
        ))
    })?;
    fs::create_dir_all(directory).map_err(|error| {
        CreateMigrationError::Io(format!(
            "{}: cannot create migration directory: {error}",
            directory.display()
        ))
    })?;
    let path = directory.join(file_name);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| {
            CreateMigrationError::Io(format!(
                "{}: cannot create migration file: {error}",
                path.display()
            ))
        })?;
    let template = format!("-- {name}\n-- +terlan Up\n-- Write forward migration SQL here.\n\n-- +terlan Down\n-- Write optional local rollback SQL here.\n");
    if let Err(error) = file.write_all(template.as_bytes()) {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(CreateMigrationError::Io(format!(
            "{}: cannot write migration file: {error}",
            path.display()
        )));
    }
    Ok(path)
}
