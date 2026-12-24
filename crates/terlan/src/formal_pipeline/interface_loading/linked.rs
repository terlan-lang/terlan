//! Reuse source-derived summaries during one source link. Each provider still
//! resolves its own sources and checks its own dependency closure.

use super::*;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

/// A captured source changed or could no longer be read before publication.
#[derive(Debug)]
pub(crate) struct SourceChange {
    path: PathBuf,
    cause: Option<std::io::Error>,
}

impl std::fmt::Display for SourceChange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "project source changed during compilation: {}",
            self.path.display()
        )
    }
}

impl std::error::Error for SourceChange {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause.as_ref().map(|error| error as _)
    }
}

/// One immutable generation between serial interface preparation and the
/// worker join. Never retain the bundle across checked publications.
#[derive(Default)]
pub(crate) struct FrontierInputs {
    sources: BTreeMap<PathBuf, CapturedSource>,
    bytes: usize,
    bundle: Option<(PathBuf, HashMap<String, ModuleInterface>)>,
    source_hits: AtomicUsize,
    provider_parses: AtomicUsize,
    provider_hits: AtomicUsize,
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    provider_cache: Option<DiskSourceCache>,
    provider_requests: AtomicUsize,
    bundle_hits: AtomicUsize,
    bundle_load: std::time::Duration,
    clone_micros: AtomicUsize,
    bundle_copies: AtomicUsize,
}

struct CapturedSource {
    text: String,
    provider: OnceLock<Option<Box<RawProvider>>>,
}

/// Only the syntactic summary is shared. An included struct must still be
/// expanded against the providers selected by each individual consumer.
#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
pub(super) struct RawProvider {
    pub(super) interface: ModuleInterface,
    pub(super) includes: Option<SyntaxModuleOutput>,
}

impl RawProvider {
    fn from_syntax(syntax: SyntaxModuleOutput) -> Self {
        Self {
            interface: syntax_module_output_to_interface(&syntax),
            includes: has_includes(&syntax).then_some(syntax),
        }
    }
}

// Keep imports and the exact, unexpanded source interface together. Both
// depend solely on source bytes, path and the source cache's frontend revision.
// Expanded macros, inherited fields and provider choices remain graph-local.
#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
struct ProviderEntry {
    imports: Vec<String>,
    provider: RawProvider,
}

fn provider_entry(
    scan: &mut terlan_source_cache::DiskSourceScan<'_>,
    path: &Path,
    source: &str,
) -> crate::terlan_syntax::ebnf::EbnfCompileResult<(ProviderEntry, terlan_source_cache::CacheStatus)>
{
    let mut key = b"build-provider-v1\0".to_vec();
    key.extend_from_slice(path.as_os_str().as_encoded_bytes());
    scan.get_or_try_insert(&key, source.as_bytes(), || {
        let syntax = super::super::parse_source_as_syntax_output(&path.to_string_lossy(), source)?;
        let imports =
            crate::commands::source_layout::syntax_module_source_provider_identities(&syntax);
        Ok(ProviderEntry {
            imports,
            provider: RawProvider::from_syntax(syntax),
        })
    })
}

/// One traversal publishes a bounded batch of raw providers. The calling
/// graph still selects the provider path and expands inherited declarations.
pub(super) struct ProviderScan<'a> {
    scan: Option<terlan_source_cache::DiskSourceScan<'a>>,
    hits: usize,
    misses: usize,
    pub(super) shared: usize,
}

impl<'a> ProviderScan<'a> {
    pub(super) fn new(cache: Option<&'a DiskSourceCache>) -> Self {
        Self {
            scan: cache.map(DiskSourceCache::scan),
            hits: 0,
            misses: 0,
            shared: 0,
        }
    }

    pub(super) fn load(&mut self, path: &str, source: &str) -> Option<RawProvider> {
        let Some(scan) = &mut self.scan else {
            let syntax = super::super::parse_source_as_syntax_output(path, source).ok()?;
            return Some(RawProvider::from_syntax(syntax));
        };
        let (entry, status) = provider_entry(scan, Path::new(path), source).ok()?;
        match status {
            terlan_source_cache::CacheStatus::Hit => self.hits += 1,
            terlan_source_cache::CacheStatus::Miss => self.misses += 1,
        }
        Some(entry.provider)
    }

    pub(super) fn finish(self, path: &str) {
        if let Some(scan) = self.scan {
            scan.finish();
            if crate::compiler_timings::frontend_enabled() {
                eprintln!(
                    "terlc timing: frontend.provider-cache: {path}: hits={} misses={} shared={}",
                    self.hits, self.misses, self.shared
                );
            }
        }
    }
}

impl FrontierInputs {
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    pub(crate) fn set_provider_cache(&mut self, cache: Option<DiskSourceCache>) {
        self.provider_cache = cache;
    }

    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    pub(crate) fn cached_imports(
        scan: &mut terlan_source_cache::DiskSourceScan<'_>,
        path: &Path,
        source: &str,
    ) -> crate::terlan_syntax::ebnf::EbnfCompileResult<(
        Vec<String>,
        terlan_source_cache::CacheStatus,
    )> {
        let (entry, status) = provider_entry(scan, path, source)?;
        Ok((entry.imports, status))
    }

    fn prepare_provider(&self, path: &str, source: &str) -> Option<Box<RawProvider>> {
        #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
        if let Some(cache) = &self.provider_cache {
            let mut scan = cache.scan();
            let (entry, status) = provider_entry(&mut scan, Path::new(path), source).ok()?;
            // The import scan already touched every hit in source order.
            // Persist a miss for builds without a preceding import scan.
            if status == terlan_source_cache::CacheStatus::Miss {
                scan.finish();
            }
            match status {
                terlan_source_cache::CacheStatus::Hit => &self.provider_hits,
                terlan_source_cache::CacheStatus::Miss => &self.provider_parses,
            }
            .fetch_add(1, Ordering::Relaxed);
            return Some(Box::new(entry.provider));
        }
        self.provider_parses.fetch_add(1, Ordering::Relaxed);
        let syntax = super::super::parse_source_as_syntax_output(path, source).ok()?;
        Some(Box::new(RawProvider::from_syntax(syntax)))
    }

    pub(crate) fn capture(&mut self, path: &Path, text: String) {
        if self.sources.len() < 4096 && text.len() <= 64 * 1024 * 1024 - self.bytes {
            self.bytes += text.len();
            self.sources.insert(
                path.to_owned(),
                CapturedSource {
                    text,
                    provider: OnceLock::new(),
                },
            );
        }
    }

    pub(crate) fn source(&self, path: &Path) -> Option<&str> {
        let text = self.sources.get(path)?;
        self.source_hits.fetch_add(1, Ordering::Relaxed);
        Some(&text.text)
    }

    pub(crate) fn load_bundle(&mut self, dir: &Path) {
        let started = std::time::Instant::now();
        let mut interfaces = HashMap::new();
        load_interfaces_from_dir(dir, &mut interfaces);
        self.bundle = Some((dir.to_owned(), interfaces));
        self.bundle_load = started.elapsed();
    }

    /// Do not accept a graph assembled while an input was edited or removed.
    pub(crate) fn validate(&self) -> Result<(), SourceChange> {
        for (path, text) in &self.sources {
            let actual = std::fs::read(path);
            if actual.as_deref().ok() != Some(text.text.as_bytes()) {
                return Err(SourceChange {
                    path: path.clone(),
                    cause: actual.err(),
                });
            }
        }
        Ok(())
    }

    /// A bundle is the lowest-priority source of a reachable interface.
    /// Adjacent rows are installed later in disk order and win on ties.
    pub(super) fn supply(&self, name: &str, interfaces: &mut HashMap<String, ModuleInterface>) {
        let Some(cached) = self.bundle.as_ref().and_then(|(_, rows)| rows.get(name)) else {
            return;
        };
        use crate::terlan_hir::interface_payload_score;
        if interfaces
            .get(name)
            .is_some_and(|local| interface_payload_score(local) >= interface_payload_score(cached))
        {
            return;
        }
        let started = std::time::Instant::now();
        interfaces.insert(name.to_owned(), cached.clone());
        self.bundle_copies.fetch_add(1, Ordering::Relaxed);
        self.clone_micros
            .fetch_add(started.elapsed().as_micros() as usize, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(super) fn bundle_copies(&self) -> usize {
        self.bundle_copies.load(Ordering::Relaxed)
    }

    pub(crate) fn report(&self) {
        eprintln!(
            "terlc timing: frontend.provider-snapshot: requests={} parses={} source_cache_hits={}",
            self.provider_requests.load(Ordering::Relaxed),
            self.provider_parses.load(Ordering::Relaxed),
            self.provider_hits.load(Ordering::Relaxed)
        );
        eprintln!(
            "terlc timing: test.frontier-inputs: sources={} bytes={} source_hits={} bundle_load_us={} bundle_hits={} worker_clone_us={} bundle_copies={}",
            self.sources.len(), self.bytes, self.source_hits.load(Ordering::Relaxed),
            self.bundle_load.as_micros(), self.bundle_hits.load(Ordering::Relaxed),
            self.clone_micros.load(Ordering::Relaxed), self.bundle_copies.load(Ordering::Relaxed)
        );
    }
}

struct Entry {
    path: String,
    source: String,
    interface: ModuleInterface,
}

/// A link owns a bounded set of unexpanded summaries. Project workers also
/// borrow the same immutable snapshot of their test roots' dependencies.
#[derive(Default)]
pub(crate) struct LinkInterfaces {
    frontier: Option<Arc<FrontierInputs>>,
    inherited: Option<Arc<HashMap<String, Entry>>>,
    collecting_roots: bool,
    local_modules: BTreeSet<String>,
    entries: HashMap<String, Entry>,
    capabilities: Option<BTreeSet<String>>,
    store: Option<(PathBuf, Arc<DiskSourceCache>)>,
    source_bytes: usize,
    hits: usize,
    inherited_hits: usize,
    misses: usize,
}

impl LinkInterfaces {
    const MAX_ENTRIES: usize = 256;
    const MAX_ROOT_ENTRIES: usize = 4096;
    const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;

    pub(crate) fn project_roots() -> Self {
        Self {
            collecting_roots: true,
            ..Self::default()
        }
    }

    /// Directory checks publish all siblings before checking individual bodies.
    /// Keep their declarations visible even when two siblings never import each other.
    pub(crate) fn for_directory(modules: impl Iterator<Item = String>) -> Self {
        Self {
            local_modules: modules.collect(),
            ..Self::project_roots()
        }
    }

    pub(super) fn is_local(&self, module: &str) -> bool {
        self.local_modules.contains(module)
    }

    pub(crate) fn into_workers(self, count: usize) -> Vec<Self> {
        let inherited = Arc::new(self.entries);
        (0..count)
            .map(|_| Self {
                inherited: Some(Arc::clone(&inherited)),
                capabilities: self.capabilities.clone(),
                store: self.store.clone(),
                local_modules: self.local_modules.clone(),
                ..Self::default()
            })
            .collect()
    }

    pub(crate) fn with_frontier<T>(
        &mut self,
        inputs: &Arc<FrontierInputs>,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.frontier = Some(Arc::clone(inputs));
        let result = run(self);
        self.frontier = None;
        result
    }

    pub(crate) fn source(&self, path: &Path) -> Option<&str> {
        self.frontier.as_ref()?.source(path)
    }

    pub(super) fn raw_provider(&self, path: &str, source: &str) -> Option<&RawProvider> {
        let inputs = self.frontier.as_ref()?;
        let entry = inputs.sources.get(Path::new(path))?;
        if entry.text != source {
            return None;
        }
        inputs.provider_requests.fetch_add(1, Ordering::Relaxed);
        entry
            .provider
            .get_or_init(|| inputs.prepare_provider(path, source))
            .as_deref()
    }

    pub(super) fn bundle(&self, dir: &Path) -> Option<Arc<FrontierInputs>> {
        let inputs = self.frontier.as_ref()?;
        let (root, _) = inputs.bundle.as_ref()?;
        if root != dir {
            return None;
        }
        inputs.bundle_hits.fetch_add(1, Ordering::Relaxed);
        Some(Arc::clone(inputs))
    }

    pub(super) fn local_names(&self) -> impl Iterator<Item = &String> {
        self.local_modules.iter()
    }

    pub(super) fn provider_store(&mut self, dir: &Path) -> Option<Arc<DiskSourceCache>> {
        if let Some((path, store)) = &self.store {
            if path == dir {
                return Some(Arc::clone(store));
            }
        }
        let store = Arc::new(super::super::source_artifacts::open(dir)?);
        self.store = Some((dir.to_owned(), Arc::clone(&store)));
        Some(store)
    }

    pub(super) fn capabilities(&mut self, scan: &mut ProviderScan<'_>) -> &BTreeSet<String> {
        // Only the immutable embedded catalog determines these names.
        self.capabilities
            .get_or_insert_with(|| receiver_capability_modules(scan))
    }

    pub(super) fn lookup(
        &mut self,
        name: &str,
        path: &str,
        source: &str,
    ) -> Option<ModuleInterface> {
        if let Some(entry) = self.entries.get(name) {
            if entry.path == path && entry.source == source {
                self.hits += 1;
                return Some(entry.interface.clone());
            }
        }
        if let Some(entry) = self.inherited.as_ref().and_then(|root| root.get(name)) {
            if entry.path == path && entry.source == source {
                self.inherited_hits += 1;
                return Some(entry.interface.clone());
            }
        }
        self.misses += 1;
        None
    }

    pub(super) fn remember(&mut self, path: &str, source: &str, interface: &ModuleInterface) {
        if let Some(old) = self.entries.remove(&interface.module) {
            self.source_bytes -= old.source.len();
        }
        let limit = if self.collecting_roots {
            Self::MAX_ROOT_ENTRIES
        } else {
            Self::MAX_ENTRIES
        };
        if self.entries.len() >= limit || source.len() > Self::MAX_SOURCE_BYTES - self.source_bytes
        {
            return;
        }
        self.source_bytes += source.len();
        self.entries.insert(
            interface.module.clone(),
            Entry {
                path: path.to_owned(),
                source: source.to_owned(),
                interface: interface.clone(),
            },
        );
    }

    pub(crate) fn report(&self) {
        if crate::compiler_timings::frontend_enabled() {
            eprintln!(
                "frontend linked_interfaces hits={} misses={} entries={} source_bytes={} inherited_hits={}",
                self.hits,
                self.misses,
                self.entries.len(),
                self.source_bytes,
                self.inherited_hits
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_are_scoped_to_one_frontier_and_exact_paths() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join("Provider.terl");
        std::fs::write(&path, "first").unwrap();
        let mut inputs = FrontierInputs::default();
        inputs.capture(&path, "first".to_owned());
        inputs.load_bundle(root);
        let inputs = Arc::new(inputs);
        let mut worker = LinkInterfaces::default();
        worker.with_frontier(&inputs, |session| {
            assert_eq!(session.source(&path), Some("first"));
            assert_eq!(session.source(&root.join("nested/Provider.terl")), None);
            assert!(session.bundle(root).is_some());
            assert!(session.bundle(&root.join("other")).is_none());
        });
        assert!(worker.source(&path).is_none());
        assert!(worker.bundle(root).is_none());
        inputs.validate().unwrap();
        std::fs::write(&path, "other").unwrap();
        let changed = inputs.validate().expect_err("content changed");
        assert_eq!(changed.path, path);
        assert!(changed.cause.is_none());
        std::fs::remove_file(&path).unwrap();
        let removed = inputs.validate().expect_err("source removed");
        assert_eq!(removed.path, path);
        assert_eq!(removed.cause.unwrap().kind(), std::io::ErrorKind::NotFound);
    }
}

#[cfg(test)]
#[path = "provider_cache_test.rs"]
mod provider_cache_tests;
