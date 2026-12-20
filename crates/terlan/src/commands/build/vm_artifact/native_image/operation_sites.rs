//! Keep byte offsets out of executable IR while retaining exact debug sites.

use super::{BuildOneError, CoreModule, NativeModule};
use crate::terlan_syntax::span::Span;
use crate::terlan_typeck::CoreIntrinsicId;
use crate::terlan_typeck::{visit_core_expr_mut, CoreExpr, CoreExprSummary};
use std::collections::BTreeMap;

/// A lowering-local coordinate identifies the declaration and occurrence,
/// independent of file offsets. A cloned or inlined call keeps its original
/// coordinate even when it moves to another module. An edit that adds an
/// operation in one declaration does not renumber the next one's sites.
#[derive(Default)]
pub(in crate::commands::build::vm_artifact) struct OperationSites {
    declarations: Vec<Vec<Span>>,
    pub(in crate::commands::build::vm_artifact) diagnostics: BTreeMap<String, Vec<(Span, Span)>>,
}

impl OperationSites {
    pub(in crate::commands::build::vm_artifact) fn extract(cores: &mut [CoreModule]) -> Self {
        let mut sites = Self::default();
        for core in cores {
            let mut record = |key, span| {
                sites
                    .diagnostics
                    .entry(core.module.clone())
                    .or_default()
                    .push((key, span));
            };
            for function in &mut core.functions {
                // NativeDebugInput captured the real declaration independently.
                if let Some(source) = &mut function.source {
                    source.declaration_span = None;
                }
                let owner = sites.declarations.len();
                let mut spans = Vec::new();
                for clause in &mut function.clauses {
                    for summary in clause
                        .guard
                        .iter_mut()
                        .chain(std::iter::once(&mut clause.body))
                    {
                        // The executable root already owns every typed subtree.
                        // Keep paths to incomplete children for admission diagnostics.
                        summary.children.retain_mut(retain_missing_core);
                        index_summary(summary, owner, &mut spans, &mut record);
                    }
                }
                sites.declarations.push(spans);
            }
            for constructor in &mut core.constructors {
                if let Some(expr) = &mut constructor.physical_body {
                    let mut spans = Vec::new();
                    index_expr(expr, sites.declarations.len(), &mut spans, &mut record);
                    sites.declarations.push(spans);
                }
            }
        }
        sites
    }

    fn resolve(&self, site: Span) -> Option<Span> {
        let ordinal = site.end.checked_sub(site.start)?.checked_sub(1)?;
        self.declarations.get(site.start)?.get(ordinal).copied()
    }

    pub(super) fn covers(&self, modules: &[NativeModule]) -> bool {
        modules
            .iter()
            .flat_map(|m| &m.continuations)
            .filter_map(|c| c.source_span)
            .all(|site| self.resolve(site).is_some())
    }

    /// Run before debug encoding, object hashing or any image publication.
    pub(super) fn restore(&self, modules: &mut [NativeModule]) -> Result<(), BuildOneError> {
        for continuation in modules.iter_mut().flat_map(|m| &mut m.continuations) {
            if let Some(site) = &mut continuation.source_span {
                *site = self.resolve(*site).ok_or_else(|| {
                    BuildOneError::Message(format!(
                        "error[tvm.debug.span]: missing checked operation for continuation {}",
                        continuation.id
                    ))
                })?;
            }
        }
        Ok(())
    }
}

fn retain_missing_core(summary: &mut CoreExprSummary) -> bool {
    summary.children.retain_mut(retain_missing_core);
    summary.core_expr.is_none() || !summary.children.is_empty()
}

fn index_summary(
    summary: &mut CoreExprSummary,
    owner: usize,
    spans: &mut Vec<Span>,
    record: &mut impl FnMut(Span, Span),
) {
    if let Some(expr) = &mut summary.core_expr {
        // This is the private, rooted graph. The full checked stamp retains
        // the frontend witness, whose text can describe the expression before
        // receiver resolution. It cannot witness a rewritten expression and
        // must never be regenerated from the backend's operation coordinates.
        summary.checked_preservation_evidence = None;
        index_expr(expr, owner, spans, record);
    }
    for child in &mut summary.children {
        index_summary(child, owner, spans, record);
    }
}

fn index_expr(
    expr: &mut CoreExpr,
    owner: usize,
    spans: &mut Vec<Span>,
    record: &mut impl FnMut(Span, Span),
) {
    visit_core_expr_mut(expr, &mut |node| {
        if let CoreExpr::Intrinsic(call) = node {
            // Generated calls with no checked site must stay unlocated.
            if call.span.start < call.span.end {
                spans.push(call.span);
                let key = Span::new(owner, owner + spans.len());
                if matches!(&call.id, CoreIntrinsicId::Primitive(op) if op.uses_string_byte_offset())
                {
                    record(key, call.span);
                }
                call.span = key;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_keeps_nested_admission_gaps_and_drops_duplicate_payloads() {
        let leaf = CoreExprSummary {
            kind: "literal".into(),
            core_expr: Some(CoreExpr::Int(1)),
            checked_preservation_evidence: None,
            proof_coverage: crate::terlan_typeck::CoreProofCoverage::RuntimeBoundary,
            text: None,
            remote: None,
            operator: None,
            arity: 0,
            children: Vec::new(),
        };
        let gap = CoreExprSummary {
            core_expr: None,
            text: Some("unresolved".into()),
            ..leaf.clone()
        };
        let nested = CoreExprSummary {
            children: vec![leaf.clone(), gap.clone()],
            ..leaf.clone()
        };
        let mut children = vec![leaf.clone(), nested, leaf];
        children.retain_mut(retain_missing_core);
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].children, [gap]);
    }

    #[test]
    fn suspension_sites_follow_current_operations_and_reject_unknown_coordinates() {
        let checked = |text: &str| {
            let state = crate::CliState::default();
            crate::formal_pipeline::compile_syntax_module_through_phases_with_profile(
                "reuse.terl",
                text,
                state.diagnostic_format,
                None,
                state.native_policy,
                crate::validation::target_profile::TargetProfile::Vm,
            )
            .unwrap()
            .core
        };
        let source = "module reuse. import std.vm.Process. pub main(): Int -> let _a = Process.yield_now(); let _b = Process.yield_now(); 7.";
        let mut initial = checked(source);
        let first = OperationSites::extract(std::slice::from_mut(&mut initial));
        let mut cached = NativeModule::lower_application(&[&initial]).unwrap();
        let mut moved = checked(&source.replace("let _b", "// β\nlet _b"));
        let clean = NativeModule::lower_application(&[&moved]).unwrap();
        let current = OperationSites::extract(std::slice::from_mut(&mut moved));
        assert!(first.covers(&cached));
        assert!(current.covers(&cached));
        assert!(!OperationSites::default().covers(&cached));
        current.restore(&mut cached).unwrap();
        assert_eq!(cached, clean);
    }
}
