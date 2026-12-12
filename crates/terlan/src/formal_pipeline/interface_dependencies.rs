//! Binary interface dependency admission.

use std::collections::HashMap;
use std::path::Path;

use crate::terlan_hir::ModuleInterface;
use crate::terlan_syntax::SyntaxModuleOutput;
use crate::terlan_typeck::Diagnostic;

/// Admits dependencies already loaded from a transactional interface bundle.
///
/// Corrupt, incomplete, or incompatible `interfaces.typi` bundles are cache
/// misses at the storage boundary. Source graphs are checked by their owners,
/// so there are no independent text sidecars to parse or validate here.
pub(crate) fn check_interface_dependencies(
    _path: &Path,
    _module: &SyntaxModuleOutput,
    _cache_dir: Option<&Path>,
    _interfaces: &mut HashMap<String, ModuleInterface>,
    _source_graph: Option<&super::interface_graph::SourceInterfaceGraph>,
) -> Vec<Diagnostic> {
    Vec::new()
}
