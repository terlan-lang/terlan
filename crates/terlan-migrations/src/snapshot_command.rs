use std::{path::Path, process::ExitCode};

use serde::Deserialize;
use terlan_migrations::{
    discover_migration_files, load_migration_files, migration_engine_inputs,
    pending_migration_engine_inputs,
    schema::{
        schema_fingerprint, DatabaseSchemaSnapshot, SchemaEnum, SchemaRelation,
        DATABASE_SCHEMA_SNAPSHOT_SCHEMA,
    },
    snapshot::{
        check_schema_snapshot, default_snapshot_path, migration_snapshot_id, write_schema_snapshot,
    },
    AppliedMigration,
};

/// A database adapter supplies history and catalog from the same locked transaction.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capture {
    schema: String,
    catalog: Catalog,
    history: Vec<AppliedMigration>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    database_product: String,
    relations: Vec<SchemaRelation>,
    enums: Vec<SchemaEnum>,
    provider_metadata: Option<serde_json::Value>,
}

struct Arguments<'a> {
    directory: &'a str,
    capture: &'a str,
    output: Option<&'a str>,
    check: bool,
}

pub(super) fn run(args: &[String]) -> ExitCode {
    let Some(arguments) = parse(args) else {
        eprintln!("Usage: terlan-migrations snapshot [directory] --capture FILE|- [--output FILE] [--check]");
        return ExitCode::from(2);
    };
    match snapshot(arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn parse(args: &[String]) -> Option<Arguments<'_>> {
    let mut directory = None;
    let mut capture = None;
    let mut output = None;
    let mut check = false;
    let mut rest = args.iter();
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            "--capture" if capture.is_none() => {
                let value = rest.next()?;
                if value.starts_with('-') && value != "-" {
                    return None;
                }
                capture = Some(value.as_str());
            }
            "--output" if output.is_none() => {
                let value = rest.next()?;
                if value.starts_with('-') || value.is_empty() {
                    return None;
                }
                output = Some(value.as_str());
            }
            "--check" if !check => check = true,
            value if !value.starts_with('-') && directory.is_none() => directory = Some(value),
            _ => return None,
        }
    }
    Some(Arguments {
        directory: directory.unwrap_or("db/migrations"),
        capture: capture?,
        output,
        check,
    })
}

fn snapshot(args: Arguments<'_>) -> Result<(), String> {
    let source = super::read_source(args.capture)?;
    let mut capture: Capture = serde_json::from_str(&source)
        .map_err(|error| format!("error[db.snapshot.capture]: Invalid catalog capture: {error}"))?;
    if capture.schema != "terlan.schema-capture.v1"
        || capture.catalog.database_product != "PostgreSQL"
    {
        return Err("error[db.snapshot.unsupported_contract]: Unsupported catalog capture contract or database product.".into());
    }
    let history = super::validate_history(capture.history)?;
    let directory = Path::new(args.directory);
    let files = discover_migration_files(directory)
        .map_err(|error| format!("{}: {}", error.path.display(), error.message))?;
    let migrations = load_migration_files(&files)
        .map_err(|error| format!("{}:{}: {}", error.path.display(), error.line, error.message))?;
    let pending =
        pending_migration_engine_inputs(&migrations, &history).map_err(|error| error.message)?;
    if !pending.is_empty() {
        return Err(format!("error[db.snapshot.pending_migrations]: Apply {} pending migration(s) before capturing the schema.", pending.len()));
    }
    // The existing snapshot format orders relation/type identities by Rust string order.
    capture
        .catalog
        .relations
        .sort_by(|a, b| (&a.schema, &a.name).cmp(&(&b.schema, &b.name)));
    capture
        .catalog
        .enums
        .sort_by(|a, b| (&a.schema, &a.name).cmp(&(&b.schema, &b.name)));
    let snapshot = DatabaseSchemaSnapshot {
        schema: DATABASE_SCHEMA_SNAPSHOT_SCHEMA.into(),
        database_product: capture.catalog.database_product,
        migration_snapshot_id: migration_snapshot_id(&migration_engine_inputs(&migrations)),
        schema_fingerprint: schema_fingerprint(
            &capture.catalog.relations,
            &capture.catalog.enums,
            capture.catalog.provider_metadata.as_ref(),
        )?,
        provider_metadata: capture.catalog.provider_metadata,
        relations: capture.catalog.relations,
        enums: capture.catalog.enums,
    };
    let path = args
        .output
        .map(Into::into)
        .unwrap_or_else(|| default_snapshot_path(directory));
    if args.check {
        check_schema_snapshot(&path, &snapshot)?;
    } else {
        write_schema_snapshot(&path, &snapshot)?;
    }
    println!(
        "{} schema snapshot {}",
        if args.check { "validated" } else { "wrote" },
        path.display()
    );
    Ok(())
}
