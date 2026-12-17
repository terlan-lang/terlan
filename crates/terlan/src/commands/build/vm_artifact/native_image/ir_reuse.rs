//! One replaceable lowering snapshot per executable root, separate from the
//! sealed image. Exact CoreIR hits still rebuild source-dependent metadata.

#[path = "ir_reuse/layout_table.rs"]
mod layout_table;
use layout_table::StoredModules;
use std::io::{Read, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::NativeModule;
use crate::compiler::native_ir::{FunctionReuse, LoweringProofs};

const SCHEMA: &[u8] = b"terlan-native-ir-v5";
const MAX_FILE: usize = 48 * 1024 * 1024;
const MAX_DECODED: usize = 256 * 1024 * 1024;

/// The context includes the compiler, ABI, policy and executable roots. The
/// identity additionally covers all checked CoreIR and imported signatures.
pub(in crate::commands::build::vm_artifact) struct IrReuse {
    pub(in crate::commands::build::vm_artifact) path: PathBuf,
    pub(in crate::commands::build::vm_artifact) context: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot<M> {
    pub(super) identity: String,
    pub(super) modules: M,
    functions: LoweringProofs,
}

type Prior = Snapshot<Vec<NativeModule>>;

impl IrReuse {
    fn binding(&self, body: &[u8]) -> [u8; 32] {
        Sha256::new()
            .chain_update(SCHEMA)
            .chain_update(self.context.as_bytes())
            .chain_update(body)
            .finalize()
            .into()
    }

    pub(super) fn load(&self) -> Option<Prior> {
        let metadata = std::fs::symlink_metadata(&self.path).ok()?;
        if !metadata.is_file() || metadata.len() > MAX_FILE as u64 {
            return None;
        }
        let mut bytes = Vec::new();
        std::fs::File::open(&self.path)
            .ok()?
            .take(MAX_FILE as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        let (digest, body) = bytes.split_at_checked(32)?;
        if bytes.len() > MAX_FILE || digest != self.binding(body) {
            return None;
        }
        let mut decoder = zstd::stream::Decoder::new(body).ok()?;
        decoder.window_log_max(23).ok()?;
        let mut raw = Vec::new();
        decoder
            .take(MAX_DECODED as u64 + 1)
            .read_to_end(&mut raw)
            .ok()?;
        if raw.len() > MAX_DECODED {
            return None;
        }
        let snapshot: Snapshot<StoredModules<'static>> =
            crate::support::deserialize_json_with_depth_limit(&raw).ok()?;
        drop(raw);
        let modules = snapshot.modules.restore()?;
        if modules.is_empty() {
            return None;
        }
        super::validate_export_id_uniqueness(&modules).ok()?;
        NativeModule::validate_restored_application(&modules).ok()?;
        Some(Snapshot {
            modules,
            identity: snapshot.identity,
            functions: snapshot.functions,
        })
    }

    pub(super) fn encode(
        &self,
        identity: &str,
        modules: &[NativeModule],
        branches: FunctionReuse,
    ) -> Option<Vec<u8>> {
        let snapshot = Snapshot {
            identity: identity.to_owned(),
            modules: StoredModules::capture(modules)?,
            functions: branches.finish(),
        };
        let mut compressed = vec![0; 32];
        {
            let output = Limited {
                inner: &mut compressed,
                remaining: MAX_FILE - 32,
            };
            let mut encoder = zstd::stream::Encoder::new(output, 1).ok()?;
            let mut bounded = Limited {
                inner: &mut encoder,
                remaining: MAX_DECODED,
            };
            let mut writer = std::io::BufWriter::with_capacity(64 * 1024, &mut bounded);
            serde_json::to_writer(&mut writer, &snapshot).ok()?;
            writer.flush().ok()?;
            drop(writer);
            encoder.finish().ok()?;
        }
        if compressed.len() > MAX_FILE {
            return None;
        }
        let binding = self.binding(&compressed[32..]);
        compressed[..32].copy_from_slice(&binding);
        Some(compressed)
    }
}

// Bound both sides of compression. An oversized snapshot simply opts out.
struct Limited<W> {
    inner: W,
    remaining: usize,
}

impl<W: Write> Write for Limited<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(std::io::Error::other("native IR exceeds reuse budget"));
        }
        let written = self.inner.write(bytes)?;
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

pub(super) fn branches(previous: Option<Prior>) -> FunctionReuse {
    previous.map_or_else(FunctionReuse::default, |snapshot| {
        FunctionReuse::from_prior(snapshot.functions, snapshot.modules)
    })
}

pub(super) fn trace(exact: bool, branches: Option<&FunctionReuse>, modules: &[NativeModule]) {
    let total: usize = modules.iter().map(|module| module.functions.len()).sum();
    if let Some(cache) = branches {
        let (candidates, lowered, attempts) = cache.lowering_work();
        let reused = cache.hits();
        eprintln!("terlc native-aot: ir-reuse: exact={exact} emitted={total} candidates={candidates} lowered={lowered} attempts={attempts} reused={reused}");
    } else if exact {
        eprintln!("terlc native-aot: ir-reuse: exact=true emitted={total} candidates=0 lowered=0 attempts=0 reused=0");
    } else {
        eprintln!("terlc native-aot: ir-reuse: exact=false emitted={total} disabled");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::native_ir::NativeCodegenPolicy;
    use crate::terlan_typeck::CoreModule;

    fn checked(source: &str) -> CoreModule {
        let state = crate::CliState::default();
        crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
            "reuse.terl",
            source,
            state.diagnostic_format,
            None,
            state.native_policy,
            crate::validation::target_profile::TargetProfile::Vm,
        )
        .expect("checked branch fixture")
        .core
    }

    fn lower(source: &str, cache: &FunctionReuse) -> Vec<NativeModule> {
        NativeModule::lower_incremental_application(
            vec![checked(source)],
            NativeCodegenPolicy::Development,
            Some(cache),
        )
        .unwrap()
    }

    #[test]
    fn changing_one_shared_leaf_preserves_siblings_and_matches_fresh_ir() {
        let directory = tempfile::tempdir().unwrap();
        let mut cache = IrReuse {
            path: directory.path().join("ir.zst"),
            context: "dev".into(),
        };
        let source = "module reuse. pub leaf(): Int -> 1. pub sibling(): Int -> 2. pub main(): Int -> leaf() + sibling(). pub second(): Int -> leaf().";
        let initial = FunctionReuse::default();
        let modules = lower(source, &initial);
        assert_eq!(initial.lowering_work(), (4, 4, 4));
        let bytes = cache.encode("old", &modules, initial).unwrap();
        std::fs::write(&cache.path, &bytes).unwrap();
        let restored = cache.load().unwrap();
        assert_eq!(restored.modules, modules);
        let reuse = branches(Some(restored));
        let edited = source.replace("-> 1.", "-> 3.");
        let result = lower(&edited, &reuse);
        assert_ne!(result, modules);
        assert_eq!(
            result,
            NativeModule::lower_application(&[&checked(&edited)]).unwrap()
        );
        assert_eq!(reuse.lowering_work(), (4, 1, 1));
        assert_eq!(reuse.hits(), 3, "only the changed leaf needs lowering");

        cache.context = "coverage".into();
        assert!(cache.load().is_none());
        cache.context = "dev".into();
        let mut damaged = bytes.clone();
        damaged[33] ^= 1;
        std::fs::write(&cache.path, damaged).unwrap();
        assert!(cache.load().is_none());
        std::fs::write(&cache.path, &bytes[..bytes.len() / 2]).unwrap();
        assert!(cache.load().is_none());
    }

    #[test]
    fn suspension_reuse_tracks_callee_contracts_and_independent_branches() {
        let source = r#"module reuse.
import std.vm.Process.
pub leaf(n: Int): Int -> let _park = Process.yield_now(); n + 1.
pub sibling(n: Int): Int -> let _park = Process.yield_now(); n + 2.
pub caller(n: Int): Int -> leaf(n) + 3.
pub recurse(n: Int): Int -> if { n == 0 -> 0; _ -> recurse(n - 1) }."#;
        let initial = FunctionReuse::default();
        let modules = lower(source, &initial);
        let cache = FunctionReuse::from_prior(initial.finish(), modules.clone());
        assert_eq!(lower(source, &cache), modules);
        assert_eq!(cache.lowering_work(), (4, 0, 0));
        assert_eq!(cache.hits(), 4);

        // Keep every declaration span and signature stable. The new leaf
        // continuation has a different body and is consumed by caller.
        let edited = source.replace("n + 1.", "n + 4.");
        let cache = FunctionReuse::from_prior(cache.finish(), modules.clone());
        let actual = lower(&edited, &cache);
        assert_ne!(actual, modules);
        assert_eq!(
            actual,
            NativeModule::lower_application(&[&checked(&edited)]).unwrap()
        );
        assert_eq!(cache.lowering_work().1, 2);
        assert_eq!(cache.hits(), 2);
    }

    #[test]
    fn captured_suspending_callbacks_restore_with_their_factory() {
        let source = r#"module reuse.
import std.vm.Process.
at_least(minimum: Int): ((Int) -> Bool) ->
    (value) ->
        let _parked = Process.yield_now();
        value >= minimum.
pub apply(value: Int, predicate: (Int) -> Bool): Bool -> predicate(value).
pub check(): Bool -> apply(7, at_least(5)) and not apply(3, at_least(5)).
pub sibling(): Int -> 1."#;
        let initial = FunctionReuse::default();
        let before = lower(source, &initial);
        let cache = FunctionReuse::from_prior(initial.finish(), before);
        let edited = source.replace("-> 1.", "-> 2.");
        let actual = lower(&edited, &cache);
        assert_eq!(
            actual,
            NativeModule::lower_application(&[&checked(&edited)]).unwrap()
        );
        assert_eq!(cache.lowering_work().1, 1);
        let cache = FunctionReuse::from_prior(cache.finish(), actual.clone());
        let changed = edited.replace(">= minimum", "<= minimum");
        let result = lower(&changed, &cache);
        assert_ne!(actual, result);
        assert_eq!(
            result,
            NativeModule::lower_application(&[&checked(&changed)]).unwrap()
        );
    }

    #[test]
    fn recursive_calls_and_changed_indices_match_clean_lowering() {
        let source = "module reuse. pub step(n: Int): Int -> if { n == 0 -> 0; _ -> step(n - 1) }. pub value(): Int -> 4. pub main(): Int -> value().";
        let first = FunctionReuse::default();
        let before = lower(source, &first);
        let cache = FunctionReuse::from_prior(first.finish(), before);
        let modified = format!("{source} pub before(): Int -> 5.");
        let actual = lower(&modified, &cache);
        let expected = NativeModule::lower_application(&[&checked(&modified)]).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(cache.hits(), 0);
    }
}
