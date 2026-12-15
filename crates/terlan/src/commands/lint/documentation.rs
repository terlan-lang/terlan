//! Source-only documentation audit. Receiver resolution and native planning
//! cannot change which declarations have attached documentation.

use std::path::Path;

use serde::{Deserialize, Serialize};
use terlan_source_cache::{CacheStatus, DiskSourceCache, DiskSourceScan};

use super::diagnostic::{LintDiagnostic, Severity};
use crate::terlan_syntax::{SyntaxDeclarationPayload as Decl, SyntaxModuleOutput};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Visibility {
    #[default]
    Public,
    All,
}

/// Store only missing declaration locations. A new path or visibility policy
/// may select different entries from the same source without reusing paths.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Missing {
    offset: usize,
    public: bool,
}

pub(super) fn open_cache(directory: &Path) -> Option<DiskSourceCache> {
    let revision = concat!(
        "lint-docs-v1:",
        env!("TERLAN_CHECKED_FRONTEND_REVISION_SHA256"),
        ":",
        env!("TERLAN_LINT_REVISION_SHA256"),
        ":",
        env!("TERLAN_NATIVE_BUILD_POLICY_SHA256"),
    );
    DiskSourceCache::open(
        &directory.join("lint-docs.sqlite3"),
        revision.as_bytes(),
        16_384,
        16 * 1024 * 1024,
    )
}

fn missing(module: &SyntaxModuleOutput, script: bool) -> Vec<Missing> {
    let mut diagnostics = Vec::new();
    let mut check = |docs: &[String], offset: usize, public| {
        if docs.iter().all(|line| line.trim().is_empty()) {
            diagnostics.push(Missing { offset, public });
        }
    };
    for declaration in &module.declarations {
        let public = match &declaration.payload {
            Decl::Function { name, .. } if script && name == "main" => continue,
            Decl::Import { .. } | Decl::Export { .. } => continue,
            Decl::Type { is_public, .. }
            | Decl::Struct { is_public, .. }
            | Decl::Constructor { is_public, .. }
            | Decl::Function { is_public, .. }
            | Decl::Method { is_public, .. }
            | Decl::Trait { is_public, .. }
            | Decl::TraitImpl { is_public, .. }
            | Decl::AnnotationSchema { is_public, .. } => *is_public,
            // Preserve the existing TL0006 public declaration set.
            Decl::Constant { .. }
            | Decl::ConstFunction { .. }
            | Decl::Config { .. }
            | Decl::Template { .. }
            | Decl::Raw { .. } => false,
        };
        check(&declaration.docs, declaration.span.start, public);
        match &declaration.payload {
            Decl::Trait {
                methods, constants, ..
            } => {
                for method in methods {
                    check(&method.docs, method.span.start, public && method.is_public);
                }
                for constant in constants {
                    check(&constant.docs, constant.span.start, false);
                }
            }
            Decl::TraitImpl {
                methods, constants, ..
            } => {
                for method in methods {
                    check(&method.docs, method.span.start, false);
                }
                for constant in constants {
                    check(&constant.docs, constant.span.start, false);
                }
            }
            _ => {}
        }
    }
    diagnostics.sort_by_key(|item| item.offset);
    diagnostics
}

/// A malformed source must never be cached as an empty, successful audit.
pub(super) fn audit(
    path: &Path,
    source: &str,
    visibility: Visibility,
    scan: Option<&mut DiskSourceScan<'_>>,
) -> Result<(Vec<LintDiagnostic>, CacheStatus), String> {
    let script = path
        .extension()
        .is_some_and(|extension| extension == "terls");
    let test = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with("Test.terl"));
    if visibility == Visibility::Public && (test || script) {
        return Ok((Vec::new(), CacheStatus::Miss));
    }
    let interface = path
        .extension()
        .is_some_and(|extension| extension == "terli");
    let produce = || {
        let parsed = if interface {
            crate::terlan_syntax::parse_interface_module_as_syntax_output(source)
        } else {
            super::rules::parse_lint_source(path, source)
        };
        parsed
            .map(|module| missing(&module, script))
            .map_err(|error| {
                crate::formal_pipeline::render_source_parse_error(
                    &path.to_string_lossy(),
                    &error,
                    crate::DiagnosticFormat::default(),
                )
            })
    };
    let (entries, status) = match scan {
        Some(cache) if !script => {
            cache.get_or_try_insert(&[u8::from(interface)], source.as_bytes(), produce)?
        }
        _ => (produce()?, CacheStatus::Miss),
    };
    let mut diagnostics = Vec::new();
    let mut previous = 0;
    let mut line = 1;
    let mut line_start = 0;
    for entry in entries {
        if !entry.public && visibility == Visibility::Public {
            continue;
        }
        let start = entry.offset;
        let prefix = source
            .get(previous..start)
            .ok_or_else(|| format!("invalid declaration offset in {}", path.display()))?;
        for (offset, _) in prefix.match_indices('\n') {
            line += 1;
            line_start = previous + offset + 1;
        }
        previous = start;
        diagnostics.push(LintDiagnostic {
            path: path.to_owned(),
            line,
            column: start - line_start + 1,
            rule_id: "TL0006",
            rule_name: "readability.public-docs",
            severity: Severity::Warning,
            message: if visibility == Visibility::All {
                "declarations should have documentation"
            } else {
                "public API declarations should have documentation"
            },
            fix_available: false,
        });
    }
    Ok((diagnostics, status))
}
