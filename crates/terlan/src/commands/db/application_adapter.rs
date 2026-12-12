//! Delegation to an application's package-selected migration script.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use super::ResolvedDatabaseConfig;

fn discover(directory: &Path) -> Result<Option<(PathBuf, PathBuf)>, String> {
    let directory = directory.canonicalize().map_err(|error| {
        format!(
            "cannot resolve migration directory {}: {error}",
            directory.display()
        )
    })?;
    let Some(root) = directory
        .ancestors()
        .find(|root| root.join("terlan.toml").is_file())
    else {
        return Ok(None);
    };
    let script = root.join("scripts/Migrate.terls");
    match std::fs::symlink_metadata(&script) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "cannot inspect migration adapter {}: {error}",
            script.display()
        )),
        Ok(_) if script.is_file() => Ok(Some((root.to_path_buf(), script))),
        Ok(_) => Err(format!(
            "migration adapter {} must be a readable file",
            script.display()
        )),
    }
}

fn missing_adapter() -> String {
    "error[db.migration.adapter_missing]: Live database commands require a Terlan project with scripts/Migrate.terls. Pin and fetch the database package, then initialize its runner. For PostgreSQL: terlan-migrations init --adapter postgres.Commands".into()
}

/// Checks adapter selection before starting dependencies or connecting to the database.
pub(super) fn require(directory: &Path) -> Result<(), String> {
    discover(directory)?.map(|_| ()).ok_or_else(missing_adapter)
}

/// A missing or failed adapter never falls back to built-in database execution.
pub(super) fn run(
    action: &str,
    directory: &Path,
    config: &ResolvedDatabaseConfig,
    development: bool,
    confirmed: bool,
) -> ExitCode {
    report(run_selected(
        action,
        directory,
        config,
        &[development.to_string().into(), confirmed.to_string().into()],
    ))
}

pub(super) fn snapshot(
    directory: &Path,
    config: &ResolvedDatabaseConfig,
    output: &Path,
    check: bool,
) -> ExitCode {
    // Resolve the destination relative to the caller before changing to the project root.
    let result = std::env::current_dir()
        .map_err(|error| error.to_string())
        .and_then(|cwd| {
            run_selected(
                "snapshot",
                directory,
                config,
                &[cwd.join(output).into_os_string(), check.to_string().into()],
            )
        });
    report(result)
}

fn report(result: Result<ExitCode, String>) -> ExitCode {
    match result {
        Ok(result) => result,
        Err(message) => {
            eprintln!("error[db.migration.adapter]: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run_selected(
    action: &str,
    directory: &Path,
    config: &ResolvedDatabaseConfig,
    arguments: &[OsString],
) -> Result<ExitCode, String> {
    let Some((root, script)) = discover(directory)? else {
        return Err(missing_adapter());
    };
    let compiler = std::env::current_exe().map_err(|error| error.to_string())?;
    let planner = std::env::var_os("TERLAN_MIGRATIONS").unwrap_or_else(|| {
        let adjacent =
            compiler.with_file_name(format!("terlan-migrations{}", std::env::consts::EXE_SUFFIX));
        if adjacent.is_file() {
            adjacent.into_os_string()
        } else {
            "terlan-migrations".into()
        }
    });
    let planner = PathBuf::from(planner);
    let planner = if planner.is_relative() && planner.components().count() > 1 {
        std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(planner)
    } else {
        planner
    };
    let directory = directory
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let action = if action == "migrate" { "apply" } else { action };
    let status = Command::new(compiler)
        .arg("run")
        .arg(script)
        .arg("--")
        .arg(action)
        .arg(directory)
        .args(arguments)
        .current_dir(root)
        .env("TERLAN_DATABASE_URL", config.config.url())
        .env("TERLAN_MIGRATIONS", planner)
        .status()
        .map_err(|error| format!("cannot run application migration adapter: {error}"))?;
    Ok(ExitCode::from(
        status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(1),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::db::test_support::{remove_dir, temp_db_dir};

    #[test]
    fn adapter_discovery_respects_project_boundaries_and_invalid_entries() {
        let root = temp_db_dir("application_adapter");
        std::fs::write(root.join("terlan.toml"), "[package]\nname = 'parent'\n").unwrap();
        std::fs::create_dir(root.join("scripts")).unwrap();
        std::fs::write(root.join("scripts/Migrate.terls"), "Unit.\n").unwrap();
        let child = root.join("child");
        std::fs::create_dir_all(child.join("db/migrations")).unwrap();
        assert_eq!(
            discover(&child.join("db/migrations")).unwrap().unwrap().0,
            root.canonicalize().unwrap()
        );
        std::fs::write(child.join("terlan.toml"), "[package]\nname = 'child'\n").unwrap();
        assert!(discover(&child.join("db/migrations")).unwrap().is_none());
        std::fs::create_dir_all(child.join("scripts/Migrate.terls")).unwrap();
        assert!(discover(&child.join("db/migrations")).is_err());
        remove_dir(&root);
    }
}
