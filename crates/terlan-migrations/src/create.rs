use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use time::{format_description, Duration, OffsetDateTime, PrimitiveDateTime};

/// Failure to validate a migration name or create its timestamped SQL file.
#[derive(Debug)]
pub enum CreateMigrationError {
    InvalidName(String),
    Io(String),
}

/// Append after the latest migration even if several are created in one second
/// or the local clock is behind the project's history.
pub fn create_migration(directory: &Path, name: &str) -> Result<PathBuf, CreateMigrationError> {
    crate::parse_migration_file_name(&format!("00000000000000_{name}.sql")).map_err(|error| {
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
    // Lock the directory itself, so discovery never sees a lock file as SQL.
    #[cfg(unix)]
    let _guard = {
        let dir = fs::File::open(directory)
            .map_err(|e| CreateMigrationError::Io(format!("{}: {e}", directory.display())))?;
        dir.lock()
            .map_err(|e| CreateMigrationError::Io(format!("{}: {e}", directory.display())))?;
        dir
    };
    let files = crate::discover_migration_files(directory)
        .map_err(|e| CreateMigrationError::Io(format!("{}: {}", e.path.display(), e.message)))?;
    let latest = files.last().map(|file| file.parsed.version.as_str());
    let timestamp = next_timestamp(OffsetDateTime::now_utc(), latest)?;
    let path = directory.join(format!("{timestamp}_{name}.sql"));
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

fn next_timestamp(
    now: OffsetDateTime,
    latest: Option<&str>,
) -> Result<String, CreateMigrationError> {
    let format =
        format_description::parse_borrowed::<2>("[year][month][day][hour][minute][second]")
            .map_err(|error| CreateMigrationError::Io(error.to_string()))?;
    let current = now
        .format(&format)
        .map_err(|e| CreateMigrationError::Io(e.to_string()))?;
    let Some(last) = latest.filter(|last| *last >= current.as_str()) else {
        return Ok(current);
    };
    let next = PrimitiveDateTime::parse(last, &format)
        .ok()
        .and_then(|date| date.checked_add(Duration::SECOND))
        .filter(|date| date.year() <= 9999)
        .ok_or_else(|| {
            CreateMigrationError::Io(format!("cannot allocate migration after {last}"))
        })?;
    next.format(&format)
        .map_err(|e| CreateMigrationError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_ids_follow_the_clock_and_existing_history() {
        let now = OffsetDateTime::UNIX_EPOCH;
        for (latest, expected) in [
            (None, "19700101000000"),
            (Some("19691231235959"), "19700101000000"),
            (Some("19700101000000"), "19700101000001"),
            (Some("20240228235959"), "20240229000000"),
            (Some("20261231235959"), "20270101000000"),
        ] {
            assert_eq!(next_timestamp(now, latest).unwrap(), expected);
        }
        assert!(next_timestamp(now, Some("99991231235959")).is_err());
        assert!(next_timestamp(now, Some("20261301000000")).is_err());
    }
}
