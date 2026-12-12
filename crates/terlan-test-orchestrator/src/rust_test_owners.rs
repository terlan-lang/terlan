//! Resolve changed test sources through Rust declarations and the compiled inventory.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod modules;

pub(super) fn main(arguments: impl Iterator<Item = OsString>) -> ExitCode {
    let arguments: Vec<_> = arguments.collect();
    let result = if let [root, changes, inventory] = arguments.as_slice() {
        (|| {
            let changes = fs::read_to_string(changes).map_err(|error| error.to_string())?;
            let inventory = fs::read_to_string(inventory).map_err(|error| error.to_string())?;
            resolve(Path::new(root), &changes, &inventory)
        })()
    } else {
        Err("expected <crate-root.rs> <changed-paths-file> <compiled-test-list>".into())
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

fn resolve(root: &Path, changes: &str, inventory: &str) -> Result<Vec<String>, String> {
    let names: Vec<_> = inventory
        .lines()
        .filter_map(|line| line.strip_suffix(": test"))
        .collect();
    let mut owners = BTreeMap::<PathBuf, BTreeSet<String>>::new();
    modules::visit(root, "", &mut Vec::new(), &mut owners)?;
    let mut selected = BTreeSet::new();
    for path in changes.lines().filter(|line| !line.is_empty()) {
        let path = Path::new(path);
        if !path.exists() {
            continue; // Removed files still participate in the broader owning lanes.
        }
        let canonical = path.canonicalize().map_err(|error| error.to_string())?;
        let matches: Vec<_> = owners
            .get(&canonical)
            .into_iter()
            .flatten()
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
