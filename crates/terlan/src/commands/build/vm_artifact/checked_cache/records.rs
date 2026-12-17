//! A single authenticated JSON Lines payload. The module header, CoreIR and
//! each declaration have independent nesting budgets. A record cannot refer
//! recursively to another record or provide its own depth limit.

use super::{BuildOneError, CoreModule, SyntaxModuleOutput, MAX_CHECKED_CACHE_BYTES};
use crate::support::{deserialize_json_with_depth_limit, validate_json_nesting_depth};
use crate::terlan_syntax::SyntaxDeclarationOutput;
use serde::{Deserialize, Serialize};

/// Lossless compiler-private implementation payload retained between builds.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Header {
    /// Cache schema used to reject incompatible compiler payloads.
    pub(super) schema: String,
    /// Exact compiler identity that produced the checked representation.
    pub(super) compiler: String,
    /// Native policy used by target-profile validation.
    pub(super) native_policy: String,
    /// Cryptographic identity of the implementation source bytes.
    pub(super) source_sha256: String,
    /// Deterministic interface and dependency manifest for this implementation.
    pub(super) dependency_manifest: String,
    /// Resolved callable inputs used by native lowering, including private bounds.
    pub(super) callable_identity: String,
    /// Module header only. Declarations follow in source order.
    pub(super) syntax_output: crate::terlan_syntax::SyntaxModuleOutput,
    pub(super) declaration_count: usize,
}

/// Avoid cloning the syntax tree to serialize its top-level metadata.
pub(super) fn module_header(module: &SyntaxModuleOutput) -> SyntaxModuleOutput {
    SyntaxModuleOutput {
        schema: module.schema.clone(),
        source_kind: module.source_kind,
        syntax_contract: module.syntax_contract.clone(),
        module_name: module.module_name.clone(),
        docs: module.docs.clone(),
        span: module.span,
        declarations: Vec::new(),
        contract: module.contract.clone(),
    }
}

fn append(bytes: &mut Vec<u8>, value: &impl Serialize) -> Result<(), BuildOneError> {
    serde_json::to_writer(&mut *bytes, value).map_err(|error| {
        BuildOneError::Message(format!(
            "error[build.checked_cache_encode]: cannot encode checked implementation: {error}"
        ))
    })?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_CHECKED_CACHE_BYTES {
        return Err(BuildOneError::Message(
            "error[build.checked_cache_size]: checked implementation exceeds its 64 MiB limit"
                .into(),
        ));
    }
    Ok(())
}

pub(super) fn encode(
    header: &Header,
    core: &CoreModule,
    declarations: &[SyntaxDeclarationOutput],
) -> Result<Option<Vec<u8>>, BuildOneError> {
    let mut bytes = Vec::new();
    append(&mut bytes, header)?;
    append(&mut bytes, core)?;
    for declaration in declarations {
        append(&mut bytes, declaration)?;
    }
    // Each value is complete, so depth returns to zero between records.
    Ok(validate_json_nesting_depth(&bytes).is_ok().then_some(bytes))
}

pub(super) fn decode(bytes: &[u8]) -> Option<(Header, CoreModule)> {
    if bytes.len() as u64 > MAX_CHECKED_CACHE_BYTES {
        return None;
    }
    let mut lines = bytes.strip_suffix(b"\n")?.split(|byte| *byte == b'\n');
    let mut header: Header = deserialize_json_with_depth_limit(lines.next()?).ok()?;
    if !header.syntax_output.declarations.is_empty() {
        return None;
    }
    let core = deserialize_json_with_depth_limit(lines.next()?).ok()?;
    // Never allocate from a count supplied by the artifact.
    for _ in 0..header.declaration_count {
        let declaration = deserialize_json_with_depth_limit(lines.next()?).ok()?;
        header.syntax_output.declarations.push(declaration);
    }
    lines.next().is_none().then_some((header, core))
}
