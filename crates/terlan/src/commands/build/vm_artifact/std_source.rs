//! Shared source implementation closure for native applications and tests.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::commands::source_libraries::SourceLookup;

use crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic;
use crate::terlan_typeck::CoreModule;
use crate::CliState;

use super::super::BuildOneError;
use super::compile::{compile_vm_module_with_interfaces, CompiledVmModule};

/// Compiles every reachable checked-in standard-library implementation.
///
/// Interface summaries establish types, but application images also need the
/// bodies of non-intrinsic helpers such as `std.system.Process.command/1`.
/// This traversal follows value and type imports transitively: type-only
/// providers still own the canonical schemas used at managed boundaries.
/// It removes only
/// compiler-owned primitive declarations whose executable behavior is
/// supplied directly by lowering.
pub(super) fn compile_imported_std_source_modules(
    roots: &[&CoreModule],
    active_path: &Path,
    state: &CliState,
) -> Result<Vec<CompiledVmModule>, BuildOneError> {
    let mut summaries = crate::formal_pipeline::LinkInterfaces::default();
    let mut modules = compile_source_providers(
        roots,
        &[active_path.to_path_buf()],
        |path| compile_vm_module_with_interfaces(path, state, &mut summaries),
        |module| &mut module.compiled.core,
    )?;
    modules.sort_by(|left, right| left.compiled.core.module.cmp(&right.compiled.core.module));
    Ok(modules)
}

/// Follow the same checked imports and source lookup for builds and tests.
/// Callers keep their own target policies and debug data. Already compiled
/// roots (including project dependencies) must never be loaded a second time.
pub(crate) fn compile_source_providers<M, E>(
    roots: &[&CoreModule],
    active_paths: &[PathBuf],
    mut compile: impl FnMut(&str) -> Result<M, E>,
    core: fn(&mut M) -> &mut CoreModule,
) -> Result<Vec<M>, E> {
    let mut modules = Vec::new();
    let mut seen = roots
        .iter()
        .map(|root| root.module.clone())
        .collect::<BTreeSet<_>>();
    let mut pending = roots
        .iter()
        .flat_map(|root| root.implementation_imports())
        .collect::<VecDeque<_>>();
    let mut files = active_paths
        .iter()
        .filter_map(|path| path.canonicalize().ok())
        .collect::<BTreeSet<_>>();
    let active = active_paths
        .first()
        .map(PathBuf::as_path)
        .unwrap_or(Path::new("."));
    let mut lookup = SourceLookup::new(active);
    while let Some(name) = pending.pop_front() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(path) = lookup.resolve(&name) else {
            continue;
        };
        if !files.insert(path.canonicalize().unwrap_or_else(|_| path.clone())) {
            continue;
        }
        let mut compiled = compile(&path.to_string_lossy())?;
        let provider = core(&mut compiled);
        pending.extend(provider.implementation_imports());
        remove_compiler_intrinsic_functions(provider);
        modules.push(compiled);
    }
    Ok(modules)
}

pub(crate) fn remove_compiler_intrinsic_functions(module: &mut CoreModule) {
    let module_name = module.module.clone();
    module.functions.retain(|function| {
        core_primitive_intrinsic(&module_name, &function.name, function.arity).is_none()
    });
}

#[cfg(test)]
#[path = "std_source_test.rs"]
mod tests;
