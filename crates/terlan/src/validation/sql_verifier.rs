//! Runs the verifier shipped by the explicitly selected, locked SQL dependency.
use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use crate::commands::build::{self, project_manifest};
use crate::database_schema::DatabaseSchemaSnapshot;
use crate::terlan_typeck::sql_forms::{
    bind_sql_parameters, SqlFormAnalysisError, SqlVerifier, StatementShape,
};
use wasmi::{Config, Engine, Linker, Module, Store, StoreLimitsBuilder};

pub(crate) const CACHE_KEY: &str = "sql-verifier:v1";

#[cfg(test)]
pub(crate) const POSTGRES_TEST_VERIFIER: &[u8] = include_bytes!("fixtures/postgres-verifier.wasm");

#[cfg(test)]
pub(crate) fn fixture_analysis(
    raw: &str,
    schema: Option<&DatabaseSchemaSnapshot>,
) -> Result<StatementShape, SqlFormAnalysisError> {
    static MODULE: std::sync::OnceLock<Module> = std::sync::OnceLock::new();
    let module = MODULE.get_or_init(|| {
        let mut config = Config::default();
        config.consume_fuel(true);
        Module::new(&Engine::new(&config), POSTGRES_TEST_VERIFIER)
            .expect("pinned PostgreSQL verifier fixture")
    });
    let binding = bind_sql_parameters(raw).map_err(SqlFormAnalysisError::Binding)?;
    run(
        module,
        &binding.sql,
        &vec!["Int"; binding.parameter_count],
        schema,
    )
    .map_err(|error| SqlFormAnalysisError::Package(error.to_string()))?
    .ok_or_else(|| SqlFormAnalysisError::Package("fixture did not return query analysis".into()))
}

struct Selection {
    project: PathBuf,
    alias: String,
    url: String,
    revision: String,
}

fn selection(source: &Path) -> Result<Option<Selection>, SqlFormAnalysisError> {
    let Some(project) = build::owning_project_dir_for_source(source) else {
        return Ok(None);
    };
    let manifest = project_manifest::read_project_manifest(&project.join("terlan.toml"))
        .map_err(SqlFormAnalysisError::VerifierConfiguration)?;
    let Some(alias) = manifest.sql_verifier else {
        return Ok(None);
    };
    let pinned = manifest.dependencies.into_iter().find(|dep| {
        dep.alias == alias && dep.scope == project_manifest::ProjectDependencyScope::Local
    });
    match pinned.map(|dep| dep.source) {
        Some(project_manifest::ProjectDependencySource::Git { url, rev }) => Ok(Some(Selection {
            project,
            alias,
            url,
            revision: rev,
        })),
        _ => Err(SqlFormAnalysisError::VerifierConfiguration(format!(
            "SQL verifier `{alias}` requires a pinned Git dependency"
        ))),
    }
}

/// A provider-only revision change must invalidate previously checked modules.
pub(crate) fn dependency_identity(source: &Path) -> Option<String> {
    match selection(source) {
        Ok(Some(pin)) => {
            let snapshot = match DatabaseSchemaSnapshot::discover_for_source(source) {
                Ok(Some(snapshot)) => snapshot.schema_fingerprint,
                Ok(None) => String::new(),
                Err(error) => error.to_string(),
            };
            Some(format!(
                "{}\n{}\n{}\n{snapshot}",
                pin.alias, pin.url, pin.revision
            ))
        }
        Ok(None) => None,
        Err(error) => Some(error.message()),
    }
}

struct LoadedVerifier {
    alias: String,
    module: Module,
}

/// Load lazily so modules without SQL incur no verifier instantiation or checkout lookup.
pub(crate) struct PackageVerifier<'a> {
    source: &'a Path,
    loaded: OnceCell<Result<Option<LoadedVerifier>, SqlFormAnalysisError>>,
}

impl std::fmt::Debug for PackageVerifier<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PackageVerifier")
            .field(&self.source)
            .finish()
    }
}

impl<'a> PackageVerifier<'a> {
    /// A check that invoked the package verifier must revalidate its checkout.
    pub(crate) fn was_used(&self) -> bool {
        self.loaded.get().is_some()
    }

    pub(crate) fn new(source: &'a Path) -> Self {
        Self {
            source,
            loaded: OnceCell::new(),
        }
    }
}

impl SqlVerifier for PackageVerifier<'_> {
    fn verify(
        &self,
        raw: &str,
        slots: &[&str],
        schema: Option<&DatabaseSchemaSnapshot>,
    ) -> Result<Option<StatementShape>, SqlFormAnalysisError> {
        let Some(verifier) = self
            .loaded
            .get_or_init(|| load(self.source))
            .as_ref()
            .map_err(Clone::clone)?
        else {
            return Err(SqlFormAnalysisError::MissingVerifierAnalysis);
        };
        // Binding diagnostics already come from the Terlan interpolation checker.
        let Ok(binding) = bind_sql_parameters(raw) else {
            return Ok(None);
        };
        run(&verifier.module, &binding.sql, slots, schema).map_err(|error| {
            SqlFormAnalysisError::VerifierAnalysis {
                alias: verifier.alias.clone(),
                reason: error.to_string(),
            }
        })
    }
}

fn load(source: &Path) -> Result<Option<LoadedVerifier>, SqlFormAnalysisError> {
    let Some(pin) = selection(source)? else {
        return Ok(None);
    };
    let load_error = |error: &dyn std::fmt::Display| SqlFormAnalysisError::VerifierLoad {
        alias: pin.alias.clone(),
        revision: pin.revision.clone(),
        reason: error.to_string(),
    };
    let bytes = build::sql_verifier_bytes(&pin.project, &pin.alias, &pin.url, &pin.revision)
        .map_err(|error| load_error(&error))?;
    let mut config = Config::default();
    config.consume_fuel(true);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, bytes.as_slice()).map_err(|error| load_error(&error))?;
    if module.imports().next().is_some() {
        return Err(load_error(
            &"a verifier cannot import host functions or resources",
        ));
    }
    Ok(Some(LoadedVerifier {
        alias: pin.alias,
        module,
    }))
}

/// v1 exposes linear memory, an input allocation function and a validator.
/// Each query gets a fresh instance with no imports and bounded execution.
fn run(
    module: &Module,
    sql: &str,
    slots: &[&str],
    schema: Option<&DatabaseSchemaSnapshot>,
) -> Result<Option<StatementShape>, Box<dyn std::error::Error>> {
    let limits = StoreLimitsBuilder::new()
        .memory_size(64 * 1024 * 1024)
        .memories(1)
        .tables(1)
        .table_elements(65536)
        .build();
    let mut store = Store::new(module.engine(), limits);
    store.limiter(|limits| limits);
    store.set_fuel(100_000_000)?;
    let instance = Linker::new(module.engine())
        .instantiate(&mut store, module)?
        .ensure_no_start(&mut store)?;
    let memory = instance
        .get_memory(&store, "memory")
        .ok_or("missing verifier memory")?;
    let input = instance.get_typed_func::<u32, u32>(&store, "sql_input")?;
    #[derive(serde::Serialize)]
    struct Request<'a> {
        sql: &'a str,
        parameters: &'a [&'a str],
        schema: Option<&'a DatabaseSchemaSnapshot>,
    }

    let analyze = instance.get_typed_func::<(), u64>(&store, "sql_analyze")
        .map_err(|_| "selected SQL verifier lacks sql_analyze; pin a package revision supporting typed query analysis")?;
    let json = serde_json::to_vec(&Request {
        sql,
        parameters: slots,
        schema,
    })?;
    let bytes = json.as_slice();
    let ptr = input.call(&mut store, bytes.len().try_into()?)?;
    memory.write(&mut store, ptr as usize, bytes)?;
    let packed = analyze.call(&mut store, ())?;
    let offset = (packed >> 32) as usize;
    let length = packed as u32 as usize;
    if length == 0 || length > 1024 * 1024 {
        return Err("invalid verifier response length".into());
    }
    let message = memory
        .data(&store)
        .get(offset..)
        .and_then(|data| data.get(..length))
        .ok_or("invalid verifier response address")?;
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Response {
        Ok(StatementShape),
        Error(String),
    }
    match serde_json::from_slice(message)? {
        Response::Ok(shape) => Ok(Some(shape)),
        Response::Error(error) => Err(error.into()),
    }
}
