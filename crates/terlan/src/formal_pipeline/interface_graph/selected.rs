//! Reuse silent, successful checks only for the exact prepared source closure.
//! Interface equality alone cannot certify function bodies. Source discovery,
//! provider header validation and target inference precede this lookup.

use super::{
    bundle, embedded, read_all_interfaces, source_directory, Inputs, SourceDigest,
    SourceInterfaceGraph,
};
use crate::database_schema::DatabaseSchemaSnapshot;
use crate::terlan_syntax::SyntaxModuleOutput;
use std::cell::{Cell, OnceCell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use terlan_source_cache::DiskSourceCache;

#[derive(PartialEq, serde::Serialize, serde::Deserialize)]
struct Checked {
    inputs: Inputs,
    interfaces: usize,
    // Canonical source order, independent of check or worker completion order.
    silent: Vec<bool>,
}

pub(crate) struct Selected<'a> {
    pub sources: &'a [(PathBuf, String, SyntaxModuleOutput)],
    pub roots: &'a [PathBuf],
    pub cache_dir: &'a Path,
    pub cache: Option<&'a DiskSourceCache>,
    pub native_policy: &'a str,
    pub target: &'a str,
    pub timings: bool,
}

impl Selected<'_> {
    fn identity(&self) -> [u8; 32] {
        let mut digest = SourceDigest::default();
        digest.field(&embedded());
        digest.field(self.native_policy.as_bytes());
        digest.field(self.target.as_bytes());
        digest.field(&(self.roots.len() as u64).to_le_bytes());
        for root in self.roots {
            digest.field(root.as_os_str().as_encoded_bytes());
        }
        for (file, source, _) in self.sources {
            digest.record(file, source);
        }
        digest.finish()
    }

    fn validate(&self, inputs: &Inputs) -> Result<(), &'static str> {
        let directories = self
            .sources
            .iter()
            .map(|(path, _, _)| source_directory(path))
            .collect::<BTreeSet<_>>();
        let current = std::iter::once(self.cache_dir)
            .chain(directories)
            .map(|path| bundle(&read_all_interfaces(path)));
        if !current.eq(inputs.bundles.iter().copied()) {
            return Err("sidecars");
        }
        if let Some((path, _, _)) = self.sources.first() {
            if !inputs.providers_match(Path::new(path.to_string_lossy().as_ref()), &[]) {
                return Err("providers");
            }
        }
        Ok(())
    }

    /// The caller checks every false slot and marks only silently successful
    /// graph-only results reusable. No cache transaction spans compilation.
    pub(crate) fn check(
        &self,
        needs_output: impl Fn(&Path) -> bool,
        compile: impl FnOnce(&SourceInterfaceGraph, &mut [bool]) -> Result<(), ExitCode>,
    ) -> Result<(), ExitCode> {
        let started = std::time::Instant::now();
        let partial = OnceCell::new();
        let reason = Cell::new("absent");
        let accept = |entry: &Checked| {
            if entry.silent.len() != self.sources.len() {
                reason.set("inventory");
                return false;
            }
            let mut reuse = entry.silent.clone();
            for ((path, _, _), eligible) in self.sources.iter().zip(&mut reuse) {
                // Even a module without SQL must report a newly malformed
                // or ambiguous schema. Previously present schemas always rerun.
                *eligible = *eligible
                    && !needs_output(path)
                    && matches!(DatabaseSchemaSnapshot::discover_for_source(path), Ok(None));
            }
            if reuse.contains(&false) {
                // A fresh graph is needed for outputs or volatile inputs.
                // Compare the exact observations from that graph before reuse.
                reason.set("recheck");
                let _ = partial.set((entry.inputs.clone(), reuse));
                return false;
            }
            match self.validate(&entry.inputs) {
                Ok(()) => true,
                Err(cause) => {
                    reason.set(cause);
                    false
                }
            }
        };
        let produce = || -> Result<Checked, ExitCode> {
            let mut inputs = Inputs::default();
            let graph = SourceInterfaceGraph::collect_tracked(
                self.sources
                    .iter()
                    .map(|(path, _, syntax)| (path.as_path(), syntax)),
                Some(self.cache_dir),
                self.cache,
                Some(&mut inputs),
            );
            let mut silent = match partial.get() {
                Some((previous, reuse)) if *previous == inputs => reuse.clone(),
                Some(_) => {
                    reason.set("providers");
                    vec![false; self.sources.len()]
                }
                None => vec![false; self.sources.len()],
            };
            let interfaces = graph.interfaces().len();
            if self.timings {
                self.report(
                    interfaces,
                    silent.iter().filter(|&&yes| yes).count(),
                    reason.get(),
                    started,
                );
            }
            compile(&graph, &mut silent)?;
            Ok(Checked {
                inputs,
                interfaces,
                silent,
            })
        };
        if let Some(cache) = self.cache {
            let (entry, status) = cache.get_or_try_insert_validated(
                b"\0selected-check-v1",
                &self.identity(),
                accept,
                produce,
            )?;
            if self.timings && status == terlan_source_cache::CacheStatus::Hit {
                self.report(entry.interfaces, entry.silent.len(), "unchanged", started);
            }
        } else {
            reason.set("disabled");
            produce()?;
        }
        Ok(())
    }

    fn report(&self, interfaces: usize, reused: usize, reason: &str, started: std::time::Instant) {
        let loaded = if reason == "unchanged" { 0 } else { interfaces };
        eprintln!(
            "terlc timing: check.interfaces: discovered={interfaces} loaded={loaded} reused={} reason={reason} elapsed={}ms {}",
            interfaces - loaded, started.elapsed().as_millis(), crate::compiler_timings::memory_fields(),
        );
        eprintln!(
            "terlc timing: check.selected: reused={reused} checking={}",
            self.sources.len() - reused
        );
    }
}
