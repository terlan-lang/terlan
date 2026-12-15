//! Source declarations absent from a filtered image still need a coverage entry.

use super::{canonical_path, DeclarationCallables, DeclarationCoverage, DeclarationIdentity};
use crate::terlan_purity::syntax_declaration_callable_identity;
use crate::terlan_syntax::{parse_module_as_syntax_output, SyntaxDeclarationPayload};
use crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

impl DeclarationCoverage {
    /// Merge the explicit source inventory once after all test images have contributed hits.
    pub(in crate::commands::test) fn include_explicit_sources(
        &mut self,
        roots: &[PathBuf],
    ) -> Result<(), String> {
        let mut files = BTreeSet::new();
        for root in roots {
            let root = canonical_path(root)?;
            if root.is_dir() {
                for path in crate::formal_pipeline::terlan_sources_in_dir(&root)? {
                    files.insert(canonical_path(&path)?);
                }
            } else {
                files.insert(root);
            }
        }
        let mut intrinsic_count = 0;
        for source_file in files {
            let source = std::fs::read_to_string(&source_file).map_err(|error| {
                format!(
                    "error[test.coverage.source]: cannot read `{}`: {error}",
                    source_file.display()
                )
            })?;
            let syntax = parse_module_as_syntax_output(&source).map_err(|error| {
                format!(
                    "error[test.coverage.source]: cannot parse `{}`: {error}",
                    source_file.display()
                )
            })?;
            let mut add = |name: &str, arity: usize, start: usize, end: usize| {
                let text = &source[start..end];
                let identity = DeclarationIdentity {
                    source_file: source_file.clone(),
                    span_start: start + text.len() - text.trim_start().len(),
                    span_end: end,
                };
                self.declarations
                    .entry(identity)
                    .or_insert_with(|| DeclarationCallables {
                        module: syntax.module_name.clone(),
                        function: name.to_owned(),
                        arity,
                        callable_ids: BTreeSet::new(),
                    });
            };
            for declaration in &syntax.declarations {
                // Registered compiler primitives replace their placeholder bodies
                // before execution. They have no source callable to instrument.
                if declaration
                    .annotations
                    .iter()
                    .any(|annotation| annotation.path == ["compiler", "intrinsic"])
                    && syntax_declaration_callable_identity(declaration).is_some_and(
                        |(name, arity)| {
                            core_primitive_intrinsic(&syntax.module_name, &name, arity).is_some()
                        },
                    )
                {
                    intrinsic_count += 1;
                    continue;
                }
                let span = &declaration.span;
                match &declaration.payload {
                    SyntaxDeclarationPayload::Function {
                        name,
                        params,
                        clauses,
                        is_macro: false,
                        ..
                    } if !clauses.is_empty() => add(name, params.len(), span.start, span.end),
                    SyntaxDeclarationPayload::Method {
                        name,
                        params,
                        clauses,
                        ..
                    } if !clauses.is_empty() => add(name, params.len() + 1, span.start, span.end),
                    SyntaxDeclarationPayload::Constructor { name, clauses, .. } => {
                        // Native debug records combine constructor clauses by arity.
                        let mut spans = BTreeMap::new();
                        for clause in clauses {
                            let span = spans
                                .entry(clause.params.len())
                                .or_insert((clause.span.start, clause.span.end));
                            span.0 = span.0.min(clause.span.start);
                            span.1 = span.1.max(clause.span.end);
                        }
                        for (arity, (start, end)) in spans {
                            add(name, arity, start, end);
                        }
                    }
                    SyntaxDeclarationPayload::TraitImpl { methods, .. } => {
                        for method in methods.iter().filter(|m| !m.clauses.is_empty()) {
                            add(
                                &method.name,
                                method.params.len(),
                                method.span.start,
                                method.span.end,
                            );
                        }
                    }
                    SyntaxDeclarationPayload::Trait { methods, .. } => {
                        for method in methods.iter().filter(|m| m.default_body.is_some()) {
                            add(
                                &method.name,
                                method.params.len(),
                                method.span.start,
                                method.span.end,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        if intrinsic_count > 0 {
            println!("Compiler intrinsics without executable source bodies: {intrinsic_count}");
        }
        Ok(())
    }
}
