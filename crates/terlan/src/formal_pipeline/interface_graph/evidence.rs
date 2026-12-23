//! Retain only the interface fingerprints compared with dependency manifests.
//! A hit still requires current source discovery, policy, layout, publication,
//! external provider selection (including misses), asset and SQL identities.
use super::{source_directory, SourceInterfaceGraph};
use crate::commands::artifacts::collect_syntax_dependency_hashes;
use crate::commands::interface_cache::read_all_interfaces;
use crate::commands::source_libraries::SourceLookup;
use crate::formal_pipeline::{interface_loading, EMBEDDED_STD_INTERFACES};
use crate::terlan_hir::ModuleInterface;
use crate::terlan_syntax::SyntaxModuleOutput;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use terlan_source_cache::{CacheStatus, DiskSourceCache};

#[path = "selected.rs"]
mod selected;
pub(crate) use selected::Selected;

type Hash = [u8; 32];
type Dependencies = Vec<(String, u64)>;

#[derive(Default)]
pub(crate) struct SourceDigest(Sha256);

impl SourceDigest {
    fn field(&mut self, bytes: &[u8]) {
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
    }
    pub(crate) fn record(&mut self, path: &Path, text: &str) {
        self.field(path.as_os_str().as_encoded_bytes());
        self.field(text.as_bytes());
    }
    pub(crate) fn finish(self) -> Hash {
        self.0.finalize().into()
    }
}

fn embedded() -> Hash {
    static IDENTITY: OnceLock<Hash> = OnceLock::new();
    *IDENTITY.get_or_init(|| {
        let mut digest = SourceDigest::default();
        for entry in EMBEDDED_STD_INTERFACES.iter() {
            digest.field(entry.module.as_bytes());
            digest.field(&[entry.namespace as u8]);
            digest.field(entry.source.as_bytes());
        }
        digest.finish()
    })
}

pub(in crate::formal_pipeline) fn provider(
    name: &str,
    lookup: &mut SourceLookup<'_>,
) -> Option<(PathBuf, String)> {
    let path = lookup.resolve(name)?;
    let text = std::fs::read_to_string(&path).ok()?;
    Some((path, text))
}

fn provider_digest(source: Option<&(PathBuf, String)>) -> Option<Hash> {
    source.map(|(path, text)| {
        let mut digest = SourceDigest::default();
        digest.record(path, text);
        digest.finish()
    })
}

fn bundle(rows: &[(String, String)]) -> Hash {
    let mut digest = SourceDigest::default();
    for (name, text) in rows {
        digest.field(name.as_bytes());
        digest.field(text.as_bytes());
    }
    digest.finish()
}

pub(super) fn load_bundle(
    path: &Path,
    interfaces: &mut HashMap<String, ModuleInterface>,
    inputs: Option<&mut Inputs>,
) {
    let rows = read_all_interfaces(path);
    if let Some(inputs) = inputs {
        inputs.bundles.push(bundle(&rows));
    }
    crate::terlan_hir::install_interfaces(rows, interfaces);
}

#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(in crate::formal_pipeline) struct Inputs {
    bundles: Vec<Hash>,
    providers: BTreeMap<String, Option<Hash>>,
    summaries: BTreeMap<String, Hash>,
}

fn summary(path: &Path, interface: &ModuleInterface) -> Hash {
    let mut digest = SourceDigest::default();
    digest.record(path, &interface.to_terlan_interface_text());
    for name in &interface.dependency_modules {
        digest.field(name.as_bytes());
    }
    digest.finish()
}

impl Inputs {
    pub(in crate::formal_pipeline) fn observe_summary(
        &mut self,
        path: &Path,
        interface: &ModuleInterface,
    ) {
        self.summaries
            .insert(interface.module.clone(), summary(path, interface));
    }

    pub(in crate::formal_pipeline) fn observe(
        &mut self,
        name: &str,
        source: Option<&(PathBuf, String)>,
    ) {
        self.providers
            .insert(name.to_owned(), provider_digest(source));
    }

    fn providers_match(
        &self,
        active: &Path,
        local: &[(PathBuf, String, SyntaxModuleOutput)],
    ) -> bool {
        let mut lookup = SourceLookup::new(active);
        self.providers.iter().all(|(name, expected)| {
            // Replay module lookups, never paths supplied by the cache.
            if !name.split('.').all(|part| {
                !part.is_empty() && part.chars().all(|c| c == '_' || c.is_alphanumeric())
            }) {
                return false;
            }
            let source = provider(name, &mut lookup);
            if provider_digest(source.as_ref()) == *expected {
                return true;
            }
            // Only a provider in this check's exact source snapshot can
            // change bodies. Recreate the raw interface used by lookup,
            // before macro expansion or imported trait elaboration.
            let (Some((path, text)), Some(saved)) = (source, self.summaries.get(name)) else {
                return false;
            };
            if !local.iter().any(|(file, body, syntax)| {
                file == &path && body == &text && syntax.module_name == *name
            }) {
                return false;
            }
            let Ok(syntax) = crate::formal_pipeline::source_artifacts::parse(
                None,
                &path.to_string_lossy(),
                &text,
            ) else {
                return false;
            };
            syntax.module_name == *name
                && !crate::terlan_typeck::has_struct_includes(&syntax)
                && summary(
                    &path,
                    &crate::terlan_hir::syntax_module_output_to_interface(&syntax),
                ) == *saved
        })
    }
}

#[derive(PartialEq, serde::Serialize, serde::Deserialize)]
struct Evidence {
    identity: (Hash, Hash),
    inputs: Inputs,
    count: usize,
    dependencies: Vec<Dependencies>,
}

pub(crate) struct Directory<'a> {
    pub local: &'a [(PathBuf, String, SyntaxModuleOutput)],
    pub dependencies: &'a [(PathBuf, SyntaxModuleOutput)],
    pub cache_dir: &'a Path,
    pub cache: Option<&'a DiskSourceCache>,
    pub dependency_identity: Hash,
}

impl Directory<'_> {
    fn sources(&self) -> impl Iterator<Item = (&Path, &SyntaxModuleOutput)> {
        self.local
            .iter()
            .map(|(path, _, syntax)| (path.as_path(), syntax))
            .chain(
                self.dependencies
                    .iter()
                    .map(|(path, syntax)| (path.as_path(), syntax)),
            )
    }

    /// Resolve imported trait headers before comparing directory signatures.
    /// A bare trait parameter and an omitted implementation owner are both
    /// elaborated by HIR. Neither form can be inferred from a consumer alone.
    pub(crate) fn trait_interfaces(&self) -> HashMap<String, ModuleInterface> {
        let mut traits = HashMap::new();
        let mut record = |syntax: &SyntaxModuleOutput| {
            if syntax.declarations.iter().any(|decl| {
                matches!(
                    decl.payload,
                    crate::terlan_syntax::SyntaxDeclarationPayload::Trait { .. }
                )
            }) {
                traits.insert(
                    syntax.module_name.clone(),
                    crate::terlan_hir::syntax_module_output_to_interface(syntax),
                );
            }
        };
        // Only directly referenced standard providers can supply a name in
        // the source signature. Respect shipped sources before embedded ones.
        if let Some((first, _, _)) = self.local.first() {
            let mut lookup = SourceLookup::new(first);
            let required = self
                .local
                .iter()
                .flat_map(|(_, _, syntax)| interface_loading::source_dependency_modules(syntax))
                .filter(|name| name.starts_with("std."))
                .collect::<BTreeSet<_>>();
            for name in required {
                let shipped = provider(&name, &mut lookup).and_then(|(path, text)| {
                    crate::formal_pipeline::source_artifacts::parse(
                        self.cache,
                        &path.to_string_lossy(),
                        &text,
                    )
                    .ok()
                    .filter(|syntax| syntax.module_name == name)
                });
                if let Some(syntax) = shipped.or_else(|| {
                    let embedded = EMBEDDED_STD_INTERFACES
                        .iter()
                        .find(|entry| entry.module == name && !entry.namespace)?;
                    crate::formal_pipeline::source_artifacts::parse(
                        self.cache,
                        &format!("{name}.terl"),
                        embedded.source,
                    )
                    .ok()
                }) {
                    record(&syntax);
                }
            }
        }
        for (_, syntax) in self.sources() {
            record(syntax);
        }
        traits
    }

    // With only local sources, collect() reads published interface bytes
    // and follows these module requests. validate() independently checks
    // the entire bundle and provider lookups, including misses. A source
    // dependency graph also consumes syntax directly, so keep its full key.
    fn identity(&self) -> (Hash, Hash) {
        let mut digest = SourceDigest::default();
        let local_only = self.dependencies.is_empty();
        digest.field(&[local_only as u8]);
        for (file, source, syntax) in self.local {
            if local_only {
                digest.record(file, &syntax.module_name);
                let required = interface_loading::source_dependency_modules(syntax);
                digest.field(&(required.len() as u64).to_le_bytes());
                for name in required {
                    digest.field(name.as_bytes());
                }
            } else {
                digest.record(file, source);
            }
        }
        (digest.finish(), self.dependency_identity)
    }

    fn collect(&self, inputs: &mut Inputs) -> SourceInterfaceGraph {
        if !self.dependencies.is_empty() {
            return SourceInterfaceGraph::collect_tracked(
                self.sources(),
                Some(self.cache_dir),
                self.cache,
                Some(inputs),
            );
        }
        let mut interfaces = HashMap::new();
        load_bundle(self.cache_dir, &mut interfaces, Some(inputs));
        if let Some((file, _, _)) = self.local.first() {
            let required = self
                .local
                .iter()
                .flat_map(|(_, _, module)| interface_loading::source_dependency_modules(module))
                .collect();
            let inherited = interface_loading::load_reachable_sources(
                &file.to_string_lossy(),
                required,
                &mut interfaces,
                self.cache,
                None,
                self.local
                    .iter()
                    .map(|(_, _, module)| module.module_name.clone())
                    .collect(),
                Some(inputs),
            );
            interface_loading::expand_source_interface_includes(&inherited, &mut interfaces);
        }
        interface_loading::load_embedded_std_interfaces(&mut interfaces, self.cache);
        SourceInterfaceGraph::new(interfaces)
    }

    fn validate(
        &self,
        entry: &Evidence,
        previous: &HashMap<String, Dependencies>,
    ) -> Result<(), &'static str> {
        if self.identity() != entry.identity || entry.dependencies.len() != self.local.len() {
            return Err("sources");
        }
        let mut directories = BTreeSet::new();
        if !self.dependencies.is_empty() {
            directories.extend(self.sources().map(|(path, _)| source_directory(path)));
        }
        let bundles = std::iter::once(self.cache_dir)
            .chain(directories)
            .map(|path| bundle(&read_all_interfaces(path)));
        if !bundles.eq(entry.inputs.bundles.iter().copied()) {
            return Err("sidecars");
        }
        if let Some((path, _)) = self.sources().next() {
            let local = if self.dependencies.is_empty() {
                self.local
            } else {
                &[]
            };
            if !entry
                .inputs
                .providers_match(Path::new(path.to_string_lossy().as_ref()), local)
            {
                return Err("providers");
            }
        }
        let empty = HashMap::new();
        for ((file, _, syntax), hashes) in self.local.iter().zip(&entry.dependencies) {
            let mut current = collect_syntax_dependency_hashes(syntax, &empty, Some(file), None);
            current.extend_from_slice(hashes);
            current.sort();
            if previous.get(&syntax.module_name) != Some(&current) {
                return Err("manifest-or-assets");
            }
        }
        Ok(())
    }

    /// None means every dependency still agrees with its previous manifest.
    /// On a miss retain the freshly collected graph for the actual check.
    pub(crate) fn load(
        &self,
        previous: &HashMap<String, Dependencies>,
        can_reuse: bool,
        profile: &str,
        timings: bool,
    ) -> Option<SourceInterfaceGraph> {
        let started = std::time::Instant::now();
        let mut graph = None;
        let mut produce = || {
            let mut inputs = Inputs::default();
            let fresh = self.collect(&mut inputs);
            let dependencies = self
                .local
                .iter()
                .map(|(_, _, syntax)| {
                    collect_syntax_dependency_hashes(syntax, &fresh.interfaces, None, None)
                })
                .collect();
            let count = fresh.interfaces.len();
            graph = Some(fresh);
            Ok::<_, std::convert::Infallible>(Evidence {
                identity: self.identity(),
                count,
                inputs,
                dependencies,
            })
        };
        let mut reason = "absent";
        let mut invalidated = 0;
        let (entry, status) = if let Some(cache) = self.cache {
            let mut scope = SourceDigest::default();
            scope.field(&embedded());
            scope.field(profile.as_bytes());
            if let Some((file, _)) = self.sources().next() {
                scope.field(file.as_os_str().as_encoded_bytes());
            }
            let accept = |entry: &Evidence| {
                let result = if can_reuse {
                    self.validate(entry, previous)
                } else {
                    Err("recheck")
                };
                match result {
                    Ok(()) => {
                        reason = "unchanged";
                        true
                    }
                    Err(cause) => {
                        reason = cause;
                        invalidated = entry.count;
                        false
                    }
                }
            };
            cache
                .get_or_try_insert_validated(
                    b"\0directory-interfaces-v3",
                    &scope.finish(),
                    accept,
                    produce,
                )
                .unwrap()
        } else {
            reason = "disabled";
            (produce().unwrap(), CacheStatus::Miss)
        };
        if timings {
            let reused = if status == CacheStatus::Hit {
                entry.count
            } else {
                0
            };
            eprintln!("terlc timing: check.interfaces: discovered={} loaded={} reused={} invalidated={invalidated} reason={reason} elapsed={}ms {}",
                entry.count,entry.count-reused,reused,started.elapsed().as_millis(),crate::compiler_timings::memory_fields());
        }
        graph
    }
}

#[cfg(test)]
#[path = "evidence_test.rs"]
mod tests;
