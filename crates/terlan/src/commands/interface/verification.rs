//! Read-only comparison of selected cache entries with freshly derived source contracts.

use std::path::Path;
use std::process::ExitCode;

use crate::commands::interface_cache::{self, InterfacePublication};

pub(super) fn check(directory: &Path, expected: &[InterfacePublication]) -> ExitCode {
    let mut valid = true;
    for entry in expected {
        let actual = interface_cache::read_interface(directory, &entry.module);
        let manifest = interface_cache::read_manifest(directory, &entry.module);
        if actual.as_deref() != Some(entry.interface.as_str()) || manifest != entry.manifest {
            eprintln!(
                "interface cache entry `{}` is missing, corrupt, or stale; regenerate it from source",
                entry.module
            );
            valid = false;
        }
    }
    if valid {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
