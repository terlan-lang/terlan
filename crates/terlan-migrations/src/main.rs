use std::{env, io::Read, path::Path, process::ExitCode};
mod snapshot_command;
use terlan_migrations::{
    applied_migration_from_history_row, create_migration, discover_migration_files,
    initialize_adapter, load_migration_files, migration_status, pending_migration_engine_inputs,
    AppliedMigration, CreateMigrationError, InitializeAdapterError, MigrationStatusState,
};

fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args.first().map(String::as_str) == Some("init") {
        return initialize(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("snapshot") {
        return snapshot_command::run(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("new") && (2..=3).contains(&args.len()) {
        let directory = args.get(2).map(String::as_str).unwrap_or("db/migrations");
        return match create_migration(Path::new(directory), &args[1]) {
            Ok(path) => {
                println!("created migration {}", path.display());
                ExitCode::SUCCESS
            }
            Err(CreateMigrationError::InvalidName(message)) => {
                eprintln!("{message}");
                ExitCode::from(2)
            }
            Err(CreateMigrationError::Io(message)) => {
                eprintln!("{message}");
                ExitCode::FAILURE
            }
        };
    }
    let Some((command, directory, history)) = inspection_arguments(&args) else {
        eprintln!("Usage: terlan-migrations init [project] --adapter MODULE | validate [directory] | new NAME [directory] | plan|status [directory] [--history FILE|-] | snapshot [directory] --capture FILE|- [--output FILE] [--check]");
        return ExitCode::from(2);
    };
    match inspect(command, Path::new(directory), history) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn initialize(args: &[String]) -> ExitCode {
    let mut project = None;
    let mut adapter = None;
    let mut rest = args.iter();
    let parsed = (|| {
        while let Some(argument) = rest.next() {
            match argument.as_str() {
                "--adapter" if adapter.is_none() => adapter = Some(rest.next()?.as_str()),
                value if !value.starts_with('-') && project.is_none() => project = Some(value),
                _ => return None,
            }
        }
        Some((project.unwrap_or("."), adapter?))
    })();
    let Some((project, adapter)) = parsed else {
        eprintln!("Usage: terlan-migrations init [project] --adapter MODULE");
        return ExitCode::from(2);
    };
    match initialize_adapter(Path::new(project), adapter) {
        Ok(path) => {
            println!("created adapter script {}", path.display());
            ExitCode::SUCCESS
        }
        Err(InitializeAdapterError::InvalidModule(message)) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
        Err(InitializeAdapterError::Io(message)) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn inspection_arguments(args: &[String]) -> Option<(&str, &str, Option<&str>)> {
    let (command, rest) = args.split_first()?;
    if !matches!(command.as_str(), "validate" | "plan" | "status") {
        return None;
    }
    let mut directory = None;
    let mut history = None;
    let mut rest = rest.iter();
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            "--history" if command != "validate" && history.is_none() => {
                let value = rest.next()?;
                if value.starts_with('-') && value != "-" {
                    return None;
                }
                history = Some(value.as_str());
            }
            value if !value.starts_with('-') && directory.is_none() => {
                directory = Some(value);
            }
            _ => return None,
        }
    }
    Some((command, directory.unwrap_or("db/migrations"), history))
}

fn inspect(command: &str, directory: &Path, history: Option<&str>) -> Result<(), String> {
    let files = discover_migration_files(directory)
        .map_err(|error| format!("{}: {}", error.path.display(), error.message))?;
    let migrations = load_migration_files(&files)
        .map_err(|error| format!("{}:{}: {}", error.path.display(), error.line, error.message))?;
    if command == "validate" {
        println!("validated {} migration file(s)", migrations.len());
        return Ok(());
    }
    let applied = read_history(history)?;
    if command == "plan" {
        let pending = pending_migration_engine_inputs(&migrations, &applied)
            .map_err(|error| error.message)?;
        let json = serde_json::json!({"schema": "terlan.migration-plan.v1", "pending": pending});
        println!(
            "{}",
            serde_json::to_string(&json).map_err(|error| error.to_string())?
        );
        return Ok(());
    }
    let statuses = migration_status(&migrations, &applied);
    let pending = statuses
        .iter()
        .filter(|entry| entry.state == MigrationStatusState::Pending)
        .count();
    let applied_count = statuses
        .iter()
        .filter(|entry| entry.state == MigrationStatusState::Applied)
        .count();
    println!(
        "migration status for {}: {pending} pending, {applied_count} applied",
        directory.display()
    );
    for entry in &statuses {
        println!(
            "{} {} {} {} {}",
            entry.state.label(),
            entry.version,
            entry.name,
            entry.checksum,
            entry.applied_at.as_deref().unwrap_or("-")
        );
    }
    pending_migration_engine_inputs(&migrations, &applied).map_err(|error| error.message)?;
    Ok(())
}

fn read_history(path: Option<&str>) -> Result<Vec<AppliedMigration>, String> {
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    let source = read_source(path)?;
    let rows: Vec<AppliedMigration> =
        serde_json::from_str(&source).map_err(|error| format!("{path}: {error}"))?;
    validate_history(rows)
}

fn read_source(path: &str) -> Result<String, String> {
    if path == "-" {
        let mut source = String::new();
        std::io::stdin()
            .read_to_string(&mut source)
            .map_err(|error| format!("stdin: {error}"))?;
        Ok(source)
    } else {
        std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))
    }
}

fn validate_history(rows: Vec<AppliedMigration>) -> Result<Vec<AppliedMigration>, String> {
    let mut versions = std::collections::BTreeSet::new();
    rows.into_iter()
        .map(|row| {
            if !versions.insert(row.version.clone()) {
                return Err(format!(
                    "duplicate migration history version `{}`",
                    row.version
                ));
            }
            applied_migration_from_history_row(
                &row.version,
                &row.name,
                &row.checksum,
                &row.applied_at,
            )
            .map_err(|error| error.message)
        })
        .collect()
}
