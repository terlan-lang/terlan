//! Persistent syntax artifacts; interfaces and conformance remain graph-local.

use std::path::Path;

use terlan_source_cache::{CacheStatus, DiskSourceCache, DiskSourceScan};

mod segments;
use segments::Segments;

/// Opens the bounded shared syntax store for this exact frontend and build policy.
pub(crate) fn open(directory: &Path) -> Option<DiskSourceCache> {
    let revision = concat!(
        "syntax-segments-v2:",
        env!("CARGO_PKG_VERSION"),
        ":",
        env!("TERLAN_CHECKED_FRONTEND_REVISION_SHA256"),
        ":",
        env!("TERLAN_NATIVE_BUILD_POLICY_SHA256"),
    );
    DiskSourceCache::open(
        &directory.join("source-artifacts.sqlite3"),
        revision.as_bytes(),
        // Large dependency graphs contain thousands of small modules. Bound
        // the key index separately from the compressed payload budget.
        8192,
        64 * 1024 * 1024,
    )
}

/// Reuses exact source bytes without retaining provider resolution decisions.
pub(crate) fn parse(
    cache: Option<&DiskSourceCache>,
    path: &str,
    source: &str,
) -> crate::terlan_syntax::ebnf::EbnfCompileResult<crate::terlan_syntax::SyntaxModuleOutput> {
    parse_with_status(cache, path, source).map(|(syntax, _)| syntax)
}

/// Preserve the exact cache result for check-command phase accounting.
pub(crate) fn parse_with_status(
    cache: Option<&DiskSourceCache>,
    path: &str,
    source: &str,
) -> crate::terlan_syntax::ebnf::EbnfCompileResult<(
    crate::terlan_syntax::SyntaxModuleOutput,
    CacheStatus,
)> {
    parse_cached(cache.map(Access::Immediate), path, source)
}

pub(crate) enum Access<'a, 'b> {
    Immediate(&'a DiskSourceCache),
    Scanning(&'a mut DiskSourceScan<'b>),
}

pub(crate) fn parse_cached(
    cache: Option<Access<'_, '_>>,
    path: &str,
    source: &str,
) -> crate::terlan_syntax::ebnf::EbnfCompileResult<(
    crate::terlan_syntax::SyntaxModuleOutput,
    CacheStatus,
)> {
    let produce = || super::parse_source_as_syntax_output(path, source);
    if let Some(cache) = cache {
        let split = || produce().map(Segments::split);
        let (parts, status) = match cache {
            Access::Immediate(cache) => {
                cache.get_or_try_insert(path.as_bytes(), source.as_bytes(), split)
            }
            Access::Scanning(scan) => {
                scan.get_or_try_insert(path.as_bytes(), source.as_bytes(), split)
            }
        }?;
        if let Some(syntax) = parts.restore() {
            return Ok((syntax, status));
        }
    }
    produce().map(|syntax| (syntax, CacheStatus::Miss))
}

/// Share source locations between rendered diagnostics and phase reports.
pub(crate) fn source_parse_error_details(
    error: &crate::terlan_syntax::ebnf::EbnfCompileError,
) -> (&str, usize, usize) {
    match error {
        crate::terlan_syntax::ebnf::EbnfCompileError::Parse(message, span) => {
            (message.as_str(), span.start, span.end)
        }
        crate::terlan_syntax::ebnf::EbnfCompileError::Serialize(message) => {
            (message.as_str(), 0, 0)
        }
    }
}
