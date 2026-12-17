//! One-file transactional storage for disposable compiler interfaces.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Transaction};

mod format;
use format::{decode_dependencies, decode_hash, encode_dependencies, encode_hash};

/// Persistent binary interface bundle inside a compiler cache directory.
pub const FILE_NAME: &str = "interfaces.typi";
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
            decode_manifest,
        )
        .optional()
        .ok()
        .flatten()
}

fn decode_manifest(row: &rusqlite::Row<'_>) -> rusqlite::Result<Manifest> {
    Ok(Manifest {
        syntax_schema: row.get(0)?,
        syntax_algorithm: row.get(1)?,
        syntax_fingerprint: row.get(2)?,
        source_hash: decode_hash(row.get_ref(3)?.as_blob()?)?,
        interface_hash: decode_hash(row.get_ref(4)?.as_blob()?)?,
        interface_doc_hash: decode_hash(row.get_ref(5)?.as_blob()?)?,
        dependencies: decode_dependencies(row.get_ref(6)?.as_blob()?)?,
    })
}

/// Reuse a read-only connection during one serial source-root prepass.
pub struct CheckedReader(Connection);

impl CheckedReader {
    /// Missing or incompatible storage disables reuse for this prepass.
    pub fn open(dir: &Path) -> Option<Self> {
        open_read_only(dir).map(Self)
    }

    /// Fetch a matching pair in one SQLite statement. Release the read
    /// transaction before checking the next module or publishing changes.
    pub fn read(&self, module: &str) -> Option<(Manifest, Vec<u8>)> {
        self.0
            .prepare_cached(
                "SELECT syntax_schema, syntax_algorithm, syntax_fingerprint, source_hash, \
             interface_hash, interface_doc_hash, dependencies, interface FROM module_interfaces \
             WHERE module = ?1 AND source_hash IS NOT NULL",
            )
            .ok()?
            .query_row([module], |row| Ok((decode_manifest(row)?, row.get(7)?)))
            .ok()
    }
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

/// Retire absent modules in a cache owned exclusively by one source inventory.
/// The caller must supply every live name, including unselected sources.
/// Never use this on a shared bundle or a partial directory scan.
pub fn retain_inventory(
    cache_dir: &Path,
    live: &std::collections::BTreeSet<String>,
) -> Result<(), String> {
    if !path(cache_dir).try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    let mut connection = open_writable(cache_dir)?;
    retire_absent(&mut connection, live)
        .map_err(|error| format!("cannot reconcile focused interfaces: {error}"))
}

fn retire_absent(
    connection: &mut Connection,
    live: &std::collections::BTreeSet<String>,
) -> rusqlite::Result<()> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    {
        let mut modules = transaction.prepare("SELECT module FROM module_interfaces")?;
        let mut absent = Vec::new();
        for name in modules.query_map([], |row| row.get::<_, String>(0))? {
            let name = name?;
            if !live.contains(&name) {
                absent.push(name);
            }
        }
        for name in absent {
            transaction.execute("DELETE FROM module_interfaces WHERE module=?1", [&name])?;
            transaction.execute("DELETE FROM directory_members WHERE module=?1", [&name])?;
        }
    }
    transaction.commit()
}

/// Atomically publishes a validated batch.
pub fn publish(cache_dir: &Path, entries: &[Publication]) -> Result<(), String> {
    publish_batch(cache_dir, entries, Scope::Bundle)
}

/// Replace the interfaces owned by a complete directory scan. Independent
/// source roots can share the same cache. An empty scan is significant.
pub fn publish_directory(
    cache_dir: &Path,
    root: &Path,
    entries: &[Publication],
) -> Result<(), String> {
    let root = root.canonicalize().map_err(|error| {
        format!(
            "cannot identify source directory {}: {error}",
            root.display()
        )
    })?;
    publish_batch(cache_dir, entries, Scope::Directory(&root))
}

/// Complete a checked source without transferring ownership to another root.
pub fn publish_checked_source(
    cache_dir: &Path,
    source: &Path,
    entry: &Publication,
) -> Result<(), String> {
    let canonical = source.canonicalize().ok();
    let scope = canonical.as_deref().map_or(Scope::Bundle, Scope::Checked);
    publish_batch(cache_dir, std::slice::from_ref(entry), scope)
}

#[derive(Clone, Copy)]
enum Scope<'a> {
    Bundle,
    Directory(&'a Path),
    Checked(&'a Path),
}

fn publish_batch(
    cache_dir: &Path,
    entries: &[Publication],
    scope: Scope<'_>,
) -> Result<(), String> {
    validate(entries)?;
    fs::create_dir_all(cache_dir).map_err(|error| {
        format!(
            "cannot create interface cache {}: {error}",
            cache_dir.display()
        )
    })?;
    let mut connection = open_writable(cache_dir)?;
    // Reserve the writer before reading directory ownership. Two deferred
    // readers cannot both upgrade to writers, even with a busy timeout.
    let transaction = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| format!("cannot start interface cache transaction: {error}"))?;
    if let Scope::Directory(root) = scope {
        replace_directory_members(&transaction, root, entries)
            .map_err(|error| format!("cannot reconcile source interfaces: {error}"))?;
    }
    for entry in entries {
        // Standalone bundles and checked sources from other roots supersede
        // previous ownership, even if their public interface text is identical.
        let detach = match scope {
            Scope::Bundle => true,
            Scope::Directory(_) => false,
            Scope::Checked(source) => {
                let previous: Option<Vec<u8>> = transaction
                    .query_row(
                        "SELECT root FROM directory_members WHERE module=?1",
                        [&entry.module],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|error| format!("cannot identify interface owner: {error}"))?;
                previous.is_some_and(|root| {
                    !source
                        .ancestors()
                        .any(|path| path.as_os_str().as_encoded_bytes() == root)
                })
            }
        };
        if detach {
            transaction
                .execute(
                    "DELETE FROM directory_members WHERE module=?1",
                    [&entry.module],
                )
                .map_err(|error| format!("cannot detach cached interface: {error}"))?;
        }
        publish_one(&transaction, entry)?;
    }
    transaction
        .commit()
        .map_err(|error| format!("cannot commit interface cache transaction: {error}"))
}

// Record membership in the same transaction as publication. Only rows
// previously claimed by this root can be retired. Never infer ownership
// from a module name or remove untracked sidecars on a cache upgrade.
fn replace_directory_members(
    transaction: &Transaction<'_>,
    root: &Path,
    entries: &[Publication],
) -> rusqlite::Result<()> {
    let key = root.as_os_str().as_encoded_bytes();
    let mut previous = transaction
        .prepare("SELECT module FROM directory_members WHERE root=?1")?
        .query_map([key], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    let mut claim = transaction.prepare(
        "INSERT INTO directory_members(module,root) VALUES(?1,?2) \
         ON CONFLICT(module) DO UPDATE SET root=excluded.root",
    )?;
    for entry in entries {
        if !previous.remove(&entry.module) {
            claim.execute(params![entry.module, key])?;
        }
    }
    for module in previous {
        transaction.execute("DELETE FROM module_interfaces WHERE module=?1", [&module])?;
        transaction.execute("DELETE FROM directory_members WHERE module=?1", [&module])?;
    }
    Ok(())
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
             interface_doc_hash BLOB, dependencies BLOB) WITHOUT ROWID; \
             CREATE TABLE IF NOT EXISTS directory_members (module TEXT PRIMARY KEY NOT NULL, \
             root BLOB NOT NULL) WITHOUT ROWID;"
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

#[cfg(test)]
#[path = "interface_cache_test.rs"]
mod tests;
