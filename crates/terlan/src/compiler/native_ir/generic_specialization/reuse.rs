//! Reuse a checked function's generic rewrite before native lowering.
//! Lookups see the complete signature catalog. Only generic templates and
//! private trait witnesses can contribute executable bodies to a caller.

use super::super::reuse_encoding::{digest, encode, MAX_ENTRY};

use base64::{engine::general_purpose::STANDARD, Engine};

use sha2::{Digest, Sha256};

use super::super::specialization_budget::SpecializationBudget;
use super::module::{Key, Specializations};
use super::{function_is_generic, BTreeMap, CoreFunction, CoreModule};
use crate::terlan_typeck::CoreFunctionClause;

// This is optional space inside the existing bounded IR snapshot. Large
// rewrites can opt out without evicting the final native bodies.
const MAX_REWRITES: usize = 32 * 1024 * 1024;

#[derive(Default)]
pub(in crate::compiler::native_ir) struct RewriteCache {
    prior: BTreeMap<String, String>,
    current: BTreeMap<String, String>,
    bytes: usize,
}

impl RewriteCache {
    pub(in crate::compiler::native_ir) fn new(prior: BTreeMap<String, String>) -> Self {
        Self {
            prior,
            ..Self::default()
        }
    }

    pub(in crate::compiler::native_ir) fn finish(self) -> BTreeMap<String, String> {
        self.current
    }

    pub(super) fn pass(&mut self, cores: &[CoreModule], retain: bool) -> Option<Pass<'_>> {
        // Generated JavaScript registries are external inputs to dispatch.
        if std::env::var_os("TERLAN_JS_BINDING_MANIFESTS").is_some() {
            return None;
        }
        let started = std::time::Instant::now();
        let (catalog, inputs) = catalog_keys(cores, retain)?;
        if crate::compiler_timings::native_enabled() {
            eprintln!(
                "terlc native-aot: generic-inputs: retain={retain} modules={} elapsed={}ms",
                inputs.len(),
                started.elapsed().as_millis()
            );
        }
        Some(Pass {
            cache: self,
            catalog,
            inputs,
            visited: 0,
            reused: 0,
        })
    }

    fn keep(&mut self, key: String, value: String) {
        let bytes = key.len() + value.len();
        if bytes <= MAX_REWRITES.saturating_sub(self.bytes) {
            self.current.insert(key, value);
            self.bytes += bytes;
        }
    }
}

pub(super) struct Pass<'a> {
    cache: &'a mut RewriteCache,
    catalog: String,
    inputs: BTreeMap<String, Vec<String>>,
    visited: usize,
    reused: usize,
}

type Rewrite = (
    Option<Vec<CoreFunctionClause>>,
    Vec<(Key, CoreFunction)>,
    Vec<(Key, String)>,
);

// Compress each rewrite independently so unused bodies never have to be
// expanded. Empty strings still prove no change, and raw tuples start with '['.
fn pack(raw: String) -> String {
    if raw.len() >= 256 {
        if let Ok(frame) = zstd::bulk::compress(raw.as_bytes(), 1) {
            let size = 1 + frame.len().div_ceil(3) * 4;
            if size < raw.len() {
                let mut encoded = String::with_capacity(size);
                encoded.push('z');
                STANDARD.encode_string(frame, &mut encoded);
                return encoded;
            }
        }
    }
    raw
}

fn decode(encoded: &str) -> Option<Rewrite> {
    if encoded.len() > MAX_ENTRY {
        return None;
    }
    let raw;
    let bytes = if let Some(payload) = encoded.strip_prefix('z') {
        let frame = STANDARD.decode(payload).ok()?;
        let size = zstd::zstd_safe::get_frame_content_size(&frame).ok()??;
        if size > MAX_ENTRY as u64
            || zstd::zstd_safe::find_frame_compressed_size(&frame).ok()? != frame.len()
        {
            return None;
        }
        let mut decoder = zstd::bulk::Decompressor::new().ok()?;
        decoder.window_log_max(MAX_ENTRY.ilog2()).ok()?;
        raw = decoder.decompress(&frame, size as usize).ok()?;
        if raw.len() != size as usize {
            return None;
        }
        raw.as_slice()
    } else {
        encoded.as_bytes()
    };
    crate::support::deserialize_json_with_depth_limit(bytes).ok()
}

impl Pass<'_> {
    pub(super) fn input_key(
        &self,
        module: &str,
        index: usize,
        function: &CoreFunction,
    ) -> Option<String> {
        if let Some(input) = self.inputs.get(module)?.get(index) {
            // Signature and position are bound by the ordered catalog.
            digest(&(&self.catalog, module, index, input))
        } else {
            // The worklist can append bodies after the initial inventory.
            digest(&(&self.catalog, module, index, function))
        }
    }

    pub(super) fn restore(
        &mut self,
        key: &str,
        function: &mut CoreFunction,
        module: &str,
        state: &mut Specializations,
        budget: &mut SpecializationBudget,
    ) -> Result<Option<Vec<CoreFunction>>, String> {
        self.visited += 1;
        let Some(encoded) = self.cache.prior.remove(key) else {
            return Ok(None);
        };
        let mut generated = Vec::new();
        if !encoded.is_empty() {
            let Some((clauses, bodies, reads)) = decode(&encoded) else {
                return Ok(None);
            };
            // A prior caller can change which specialization owns a local
            // slot. Only readers of that slot need a fresh rewrite.
            if reads
                .iter()
                .any(|(entry, name)| state.entries.get(entry) != Some(name))
            {
                return Ok(None);
            }
            // Verify all local symbol assignments before mutating the budget.
            let mut seen = std::collections::HashSet::new();
            for (offset, (entry, body)) in bodies.iter().enumerate() {
                if state.entries.contains_key(entry)
                    || !seen.insert(entry)
                    || body.name != format!("$aot_generic_{}_{}", entry.0, state.len() + offset)
                {
                    return Ok(None);
                }
            }
            for (entry, body) in bodies {
                // Replay every charge through the same provider, recursion and
                // application limits, even when another module changed first.
                state.admit(module, entry, budget)?;
                state.emit(body, &mut generated);
            }
            if let Some(clauses) = clauses {
                function.clauses = clauses;
            }
        }
        self.reused += 1;
        self.cache.keep(key.to_owned(), encoded);
        Ok(Some(generated))
    }

    pub(super) fn record(
        &mut self,
        key: String,
        before: &[CoreFunctionClause],
        after: &[CoreFunctionClause],
        generated: &[CoreFunction],
        state: &Specializations,
    ) {
        let changed = before != after;
        let reads = state
            .reads
            .iter()
            .flat_map(|reads| reads.iter())
            .filter(|(_, name)| !generated.iter().any(|body| body.name == name.as_str()))
            .collect::<Vec<_>>();
        if !changed && generated.is_empty() && reads.is_empty() {
            self.cache.keep(key, String::new());
            return;
        }
        let Some(admissions) = generated
            .iter()
            .map(|body| {
                let (key, _) = state.entries.iter().find(|(_, name)| **name == body.name)?;
                Some((key, body))
            })
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        // Preserve rewritten clauses, leaving the live signature and provenance intact.
        if let Some(encoded) = encode(&(changed.then_some(after), admissions, reads)) {
            self.cache.keep(key, pack(encoded));
        }
    }

    pub(super) fn report(&self, retain: bool, charges: usize) {
        if crate::compiler_timings::native_enabled() {
            eprintln!(
                "terlc native-aot: generic-reuse: retain={retain} visited={} reused={} charges={charges} cache_entries={} cache_bytes={}",
                self.visited, self.reused, self.cache.current.len(), self.cache.bytes
            );
        }
    }
}

type ModuleInputs = BTreeMap<String, Vec<String>>;

fn catalog_keys(cores: &[CoreModule], retain: bool) -> Option<(String, ModuleInputs)> {
    // A single generated module can own most signatures. Schedule hashing
    // at function granularity, but consume the digests in declaration order.
    let mut modules = cores.iter().map(|core| (core, None)).collect::<Vec<_>>();
    let mut functions = cores
        .iter()
        .flat_map(|core| &core.functions)
        .map(|function| (function, None))
        .collect::<Vec<_>>();
    let count = crate::compiler_workers::limit(modules.len() + functions.len(), 16);
    let headers = std::sync::Mutex::new(modules.iter_mut());
    let bodies = std::sync::Mutex::new(functions.iter_mut());
    crate::compiler_workers::for_each_mut("generic-inputs", &mut vec![(); count], count, |_| {
        loop {
            let Some((core, header)) = headers.lock().unwrap().next() else {
                break;
            };
            *header = digest(&(
                &core.module,
                &core.imports,
                &core.selected_function_imports,
                &core.types,
                &core.constructors,
                &core.trait_conformances,
                core.functions.len(),
            ));
        }
        loop {
            let Some((function, result)) = bodies.lock().unwrap().next() else {
                break;
            };
            *result = function_inputs(function);
        }
        Ok(())
    })
    .ok()?;
    let mut functions = functions.into_iter();
    let mut catalog = Sha256::new();
    catalog.update([u8::from(retain)]);
    let mut inputs = BTreeMap::new();
    for (core, header) in modules {
        let mut hash = Sha256::new();
        hash.update(header?);
        let mut bodies = Vec::with_capacity(core.functions.len());
        for _ in &core.functions {
            let (signature, body) = functions.next()?.1?;
            hash.update(signature);
            bodies.push(body);
        }
        catalog.update(hash.finalize());
        inputs.insert(core.module.clone(), bodies);
    }
    Some((STANDARD.encode(catalog.finalize()), inputs))
}

fn function_inputs(function: &CoreFunction) -> Option<(String, String)> {
    // Exhaustive destructuring makes new signature fields explicit.
    let CoreFunction {
        name,
        receiver_method,
        receiver_mutable,
        receiver_command,
        source,
        trait_method,
        arity,
        public,
        generic_params,
        generic_bounds,
        native_operation,
        params,
        return_type,
        core_return_type,
        clauses,
    } = function;
    // Ordinary declaration extents (notably synthetic script main's EOF)
    // belong to the local body. Cloned templates and private witnesses
    // also carry their original source into the consuming module.
    let executable = function_is_generic(function) || (!public && trait_method.is_some());
    let body = digest(&(source, clauses))?;
    let signature = digest(&(
        (
            name,
            receiver_method,
            receiver_mutable,
            receiver_command,
            trait_method,
            arity,
            public,
        ),
        (
            generic_params,
            generic_bounds,
            native_operation,
            params,
            return_type,
            core_return_type,
            clauses.is_empty(),
            executable.then_some(&body),
        ),
    ))?;
    Some((signature, body))
}

#[cfg(test)]
#[path = "reuse_test.rs"]
mod tests;
