//! One-file transactional storage for disposable compiler interfaces.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Transaction};

mod format;
use format::{decode_dependencies, decode_hash, encode_dependencies, encode_hash};

/// Persistent filename inside a compiler cache directory.
pub const FILE_NAME: &str = "interfaces.tic";
const APPLICATION_ID: i32 = 0x5449_4331;
const SCHEMA_VERSION: i32 = 1;
const MAX_INTERFACE_BYTES: usize = 16 * 1024 * 1024;
const MAX_DEPENDENCIES: usize = 65_536;
const MAX_MODULE_BYTES: usize = 1024 * 1024;

/// Incremental validity state stored beside one module interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// Syntax-contract schema name.
    pub syntax_schema: String,
    /// Syntax-contract fingerprint algorithm.
    pub syntax_algorithm: String,
    /// Syntax-contract fingerprint.
    pub syntax_fingerprint: String,
    /// Source content hash.
    pub source_hash: u64,
    /// Public type-interface hash.
    pub interface_hash: u64,
    /// Public documentation-interface hash.
    pub interface_doc_hash: u64,
    /// Ordered dependency module hashes.
    pub dependencies: Vec<(String, u64)>,
}

/// One module update admitted to an atomic publication batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    /// Fully qualified module identity.
    pub module: String,
    /// Compiler-rendered interface bytes.
    pub interface: Vec<u8>,
    /// Validity state, absent while a changed interface awaits checking.
    pub manifest: Option<Manifest>,
}

/// Returns the sole persistent interface-cache path.
pub fn path(cache_dir: &Path) -> PathBuf {
    cache_dir.join(FILE_NAME)
}

/// Reads one cached interface; corruption or incompatibility is a cache miss.
pub fn read_interface(cache_dir: &Path, module: &str) -> Option<Vec<u8>> {
    let connection = open_read_only(cache_dir)?;
    connection
        .query_row(
            "SELECT interface FROM module_interfaces WHERE module = ?1",
            [module],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
}

/// Reads one manifest; corruption or incomplete state is a cache miss.
pub fn read_manifest(cache_dir: &Path, module: &str) -> Option<Manifest> {
    let connection = open_read_only(cache_dir)?;
    connection
        .query_row(
            "SELECT syntax_schema, syntax_algorithm, syntax_fingerprint, source_hash, \
             interface_hash, interface_doc_hash, dependencies FROM module_interfaces \
             WHERE module = ?1 AND source_hash IS NOT NULL",
            [module],
            |row| {
                Ok(Manifest {
                    syntax_schema: row.get(0)?,
                    syntax_algorithm: row.get(1)?,
                    syntax_fingerprint: row.get(2)?,
                    source_hash: decode_hash(row.get_ref(3)?.as_blob()?)?,
                    interface_hash: decode_hash(row.get_ref(4)?.as_blob()?)?,
                    interface_doc_hash: decode_hash(row.get_ref(5)?.as_blob()?)?,
                    dependencies: decode_dependencies(row.get_ref(6)?.as_blob()?)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
}

/// Reads every module interface in deterministic module order.
pub fn read_all_interfaces(cache_dir: &Path) -> Vec<(String, Vec<u8>)> {
    let Some(connection) = open_read_only(cache_dir) else {
        return Vec::new();
    };
    let Ok(mut statement) =
        connection.prepare("SELECT module, interface FROM module_interfaces ORDER BY module")
    else {
        return Vec::new();
    };
    let Ok(rows) = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?))) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

/// Atomically publishes a validated batch and removes obsolete text sidecars.
pub fn publish(cache_dir: &Path, entries: &[Publication]) -> Result<(), String> {
    validate(entries)?;
    fs::create_dir_all(cache_dir).map_err(|error| {
        format!(
            "cannot create interface cache {}: {error}",
            cache_dir.display()
        )
    })?;
    let mut connection = open_writable(cache_dir)?;
    let transaction = connection
        .transaction()
        .map_err(|error| format!("cannot start interface cache transaction: {error}"))?;
    for entry in entries {
        publish_one(&transaction, entry)?;
    }
    transaction
        .commit()
        .map_err(|error| format!("cannot commit interface cache transaction: {error}"))?;
    remove_legacy_sidecars(cache_dir, entries)
}

fn open_read_only(cache_dir: &Path) -> Option<Connection> {
    let connection =
        Connection::open_with_flags(path(cache_dir), OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    connection.busy_timeout(Duration::from_secs(5)).ok()?;
    connection
        .execute_batch("PRAGMA query_only=ON; PRAGMA temp_store=MEMORY;")
        .ok()?;
    schema_is_current(&connection).then_some(connection)
}

fn open_writable(cache_dir: &Path) -> Result<Connection, String> {
    let connection = Connection::open(path(cache_dir))
        .map_err(|error| format!("cannot open interface cache: {error}"))?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| format!("cannot configure interface cache timeout: {error}"))?;
    connection
        .execute_batch(
            "PRAGMA journal_mode=DELETE; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY;",
        )
        .map_err(|error| format!("cannot configure interface cache: {error}"))?;
    initialize_schema(&connection)?;
    Ok(connection)
}

fn schema_is_current(connection: &Connection) -> bool {
    let id = connection
        .pragma_query_value(None, "application_id", |row| row.get::<_, i32>(0))
        .ok();
    let version = connection
        .pragma_query_value(None, "user_version", |row| row.get::<_, i32>(0))
        .ok();
    id == Some(APPLICATION_ID) && version == Some(SCHEMA_VERSION)
}

fn initialize_schema(connection: &Connection) -> Result<(), String> {
    let id = connection
        .pragma_query_value(None, "application_id", |row| row.get::<_, i32>(0))
        .map_err(|error| format!("cannot inspect interface cache identity: {error}"))?;
    let version = connection
        .pragma_query_value(None, "user_version", |row| row.get::<_, i32>(0))
        .map_err(|error| format!("cannot inspect interface cache version: {error}"))?;
    if id != 0 && id != APPLICATION_ID {
        return Err("interface cache has an unrelated file identity".to_string());
    }
    if version != 0 && version != SCHEMA_VERSION {
        return Err(format!("unsupported interface cache version {version}"));
    }
    connection
        .execute_batch(&format!(
            "PRAGMA application_id={APPLICATION_ID}; PRAGMA user_version={SCHEMA_VERSION}; \
             CREATE TABLE IF NOT EXISTS module_interfaces (module TEXT PRIMARY KEY NOT NULL, \
             interface BLOB NOT NULL, syntax_schema TEXT, syntax_algorithm TEXT, \
             syntax_fingerprint TEXT, source_hash BLOB, interface_hash BLOB, \
             interface_doc_hash BLOB, dependencies BLOB) WITHOUT ROWID;"
        ))
        .map_err(|error| format!("cannot initialize interface cache: {error}"))
}

fn publish_one(transaction: &Transaction<'_>, entry: &Publication) -> Result<(), String> {
    let Some(manifest) = entry.manifest.as_ref() else {
        transaction.execute(
            "INSERT INTO module_interfaces(module,interface) VALUES(?1,?2) ON CONFLICT(module) \
             DO UPDATE SET interface=excluded.interface, \
             syntax_schema=CASE WHEN module_interfaces.interface=excluded.interface THEN module_interfaces.syntax_schema END, \
             syntax_algorithm=CASE WHEN module_interfaces.interface=excluded.interface THEN module_interfaces.syntax_algorithm END, \
             syntax_fingerprint=CASE WHEN module_interfaces.interface=excluded.interface THEN module_interfaces.syntax_fingerprint END, \
             source_hash=CASE WHEN module_interfaces.interface=excluded.interface THEN module_interfaces.source_hash END, \
             interface_hash=CASE WHEN module_interfaces.interface=excluded.interface THEN module_interfaces.interface_hash END, \
             interface_doc_hash=CASE WHEN module_interfaces.interface=excluded.interface THEN module_interfaces.interface_doc_hash END, \
             dependencies=CASE WHEN module_interfaces.interface=excluded.interface THEN module_interfaces.dependencies END",
            params![entry.module, entry.interface],
        ).map_err(|error| format!("cannot publish cached interface `{}`: {error}", entry.module))?;
        return Ok(());
    };
    transaction.execute(
        "INSERT INTO module_interfaces VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(module) \
         DO UPDATE SET interface=excluded.interface,syntax_schema=excluded.syntax_schema, \
         syntax_algorithm=excluded.syntax_algorithm,syntax_fingerprint=excluded.syntax_fingerprint, \
         source_hash=excluded.source_hash,interface_hash=excluded.interface_hash, \
         interface_doc_hash=excluded.interface_doc_hash,dependencies=excluded.dependencies",
        params![entry.module, entry.interface, manifest.syntax_schema, manifest.syntax_algorithm,
            manifest.syntax_fingerprint, encode_hash(manifest.source_hash),
            encode_hash(manifest.interface_hash), encode_hash(manifest.interface_doc_hash),
            encode_dependencies(&manifest.dependencies)],
    ).map_err(|error| format!("cannot publish cached interface `{}`: {error}", entry.module))?;
    Ok(())
}

fn validate(entries: &[Publication]) -> Result<(), String> {
    for entry in entries {
        if entry.module.is_empty() || entry.module.len() > MAX_MODULE_BYTES {
            return Err("cached interface module identity is invalid".to_string());
        }
        if entry.interface.len() > MAX_INTERFACE_BYTES {
            return Err(format!("cached interface `{}` is oversized", entry.module));
        }
        if entry
            .manifest
            .as_ref()
            .is_some_and(|value| value.dependencies.len() > MAX_DEPENDENCIES)
        {
            return Err(format!(
                "cached interface `{}` has too many dependencies",
                entry.module
            ));
        }
    }
    Ok(())
}

fn remove_legacy_sidecars(cache_dir: &Path, entries: &[Publication]) -> Result<(), String> {
    for entry in entries {
        for suffix in [".typi", ".typi.deps", ".typi.hash"] {
            let path = cache_dir.join(format!("{}{suffix}", entry.module));
            if path.is_file() || path.is_symlink() {
                fs::remove_file(&path)
                    .map_err(|error| format!("cannot remove {}: {error}", path.display()))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "interface_cache_test.rs"]
mod tests;
