//! Resolve changed test sources through Rust declarations and the compiled inventory.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod modules;

pub(super) fn main(arguments: impl Iterator<Item = OsString>) -> ExitCode {
    let arguments: Vec<_> = arguments.collect();
    let result = match arguments.as_slice() {
        [root, changes, inventory] => run(root, changes, inventory, None),
        [root, changes, inventory, option, output] if option == "--libpq-paths" => {
            run(root, changes, inventory, Some(Path::new(output)))
        }
        _ => Err("expected <crate-root.rs> <changed-paths-file> <compiled-test-list> [--libpq-paths <file>]".into()),
    };
    match result {
        Ok(filters) => {
            for filter in filters {
                println!("{filter}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error[rust.test-owner]: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    root: &OsString,
    changes: &OsString,
    inventory: &OsString,
    libpq_paths: Option<&Path>,
) -> Result<Vec<String>, String> {
    let changes = fs::read_to_string(changes).map_err(|error| error.to_string())?;
    let inventory = fs::read_to_string(inventory).map_err(|error| error.to_string())?;
    let mut deferred = BTreeSet::new();
    let filters = resolve(
        Path::new(root),
        &changes,
        &inventory,
        libpq_paths.map(|_| &mut deferred),
    )?;
    if let Some(output) = libpq_paths {
        let paths = deferred
            .into_iter()
            .map(|path| format!("{path}\n"))
            .collect::<String>();
        fs::write(output, paths).map_err(|error| error.to_string())?;
    }
    Ok(filters)
}

fn resolve(
    root: &Path,
    changes: &str,
    inventory: &str,
    mut libpq_paths: Option<&mut BTreeSet<String>>,
) -> Result<Vec<String>, String> {
    let names: Vec<_> = inventory
        .lines()
        .filter_map(|line| line.strip_suffix(": test"))
        .collect();
    let mut owners = BTreeMap::<PathBuf, BTreeSet<modules::Owner>>::new();
    modules::visit(
        root,
        &modules::Owner::default(),
        &mut Vec::new(),
        &mut owners,
    )?;
    let mut selected = BTreeSet::new();
    for path in changes.lines().filter(|line| !line.is_empty()) {
        let path = Path::new(path);
        if !path.exists() {
            continue; // Removed files still participate in the broader owning lanes.
        }
        let canonical = path.canonicalize().map_err(|error| error.to_string())?;
        let declared = owners.get(&canonical).into_iter().flatten();
        if let Some(deferred) = libpq_paths.as_deref_mut() {
            if declared.clone().any(|owner| owner.requires_libpq) {
                deferred.insert(path.display().to_string());
                if declared.clone().all(|owner| owner.requires_libpq) {
                    continue;
                }
            }
        }
        let matches: Vec<_> = declared
            .filter(|owner| libpq_paths.is_none() || !owner.requires_libpq)
            .map(|owner| &owner.prefix)
            .filter(|prefix| {
                !prefix.is_empty() && names.iter().any(|name| name.starts_with(prefix.as_str()))
            })
            .cloned()
            .collect();
        if matches.is_empty() {
            return Err(format!(
                "{} has no compiled test owner in this feature profile",
                path.display()
            ));
        }
        selected.extend(matches);
    }
    // A changed parent test module already owns its changed partitions.
    Ok(selected
        .iter()
        .filter(|filter| {
            !selected
                .iter()
                .any(|parent| parent != *filter && filter.starts_with(parent.as_str()))
        })
        .cloned()
        .collect())
}

#[cfg(test)]
mod tests;
