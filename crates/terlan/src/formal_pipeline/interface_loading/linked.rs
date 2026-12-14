//! Reuse source-derived summaries during one source link. Each provider still
//! resolves and reads its own sources and checks its own dependency closure.

use super::*;

struct Entry {
    path: String,
    source: String,
    interface: ModuleInterface,
}

/// At most one unexpanded summary per module, scoped to a single link.
/// Bound the retained source inventory independently of the syntax cache.
#[derive(Default)]
pub(crate) struct LinkInterfaces {
    entries: HashMap<String, Entry>,
    capabilities: Option<BTreeSet<String>>,
    source_bytes: usize,
    hits: usize,
    misses: usize,
}

impl LinkInterfaces {
    const MAX_ENTRIES: usize = 256;
    const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;

    pub(super) fn capabilities(&mut self) -> &BTreeSet<String> {
        // Only the immutable embedded catalog determines these names.
        self.capabilities
            .get_or_insert_with(|| receiver_capability_modules(None))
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
        self.misses += 1;
        None
    }

    pub(super) fn remember(&mut self, path: &str, source: &str, interface: &ModuleInterface) {
        if let Some(old) = self.entries.remove(&interface.module) {
            self.source_bytes -= old.source.len();
        }
        if self.entries.len() >= Self::MAX_ENTRIES
            || source.len() > Self::MAX_SOURCE_BYTES - self.source_bytes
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
                "frontend linked_interfaces hits={} misses={} entries={} source_bytes={}",
                self.hits,
                self.misses,
                self.entries.len(),
                self.source_bytes
            );
        }
    }
}
