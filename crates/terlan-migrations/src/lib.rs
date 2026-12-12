//! Database-independent migration discovery, parsing, and history comparison.
mod create;
mod init;
mod migration;
pub mod schema;
pub mod snapshot;
mod status;

pub use create::{create_migration, CreateMigrationError};
pub use init::{initialize_adapter, InitializeAdapterError};
pub use migration::*;

fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
