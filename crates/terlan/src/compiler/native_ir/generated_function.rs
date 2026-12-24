//! Single-clause helpers introduced after generic specialization.

use crate::terlan_typeck::{
    CoreExpr, CoreExprSummary, CoreFunction, CoreFunctionClause, CoreFunctionSource, CoreParam,
    CorePattern, CoreProofCoverage, CoreType,
};

/// Describe a new callable without retaining the enclosing expression tree.
/// Only declaration provenance crosses the boundary. Dispatch state, guards
/// and proof evidence belong to the original declaration.
pub(super) struct Helper<'a> {
    pub source: Option<&'a CoreFunctionSource>,
    pub name: String,
    pub params: Vec<CoreParam>,
    pub result: CoreType,
    pub kind: &'static str,
}

impl Helper<'_> {
    /// Pass the captured variables to the generated helper in parameter order.
    pub fn call(&self) -> CoreExpr {
        CoreExpr::Call {
            function: self.name.clone(),
            type_args: Vec::new(),
            args: self
                .params
                .iter()
                .map(|p| CoreExpr::Var(p.name.clone()))
                .collect(),
        }
    }

    /// Move the checked subtree into its own function and leave a typed call
    /// at this site. Each site keeps its own name and ordered captures.
    pub fn extract(self, expr: &mut CoreExpr) -> CoreFunction {
        let body = std::mem::replace(expr, self.call());
        self.build(body)
    }

    /// Wrap the checked body in a private clause with the declared result type.
    pub fn build(self, body: CoreExpr) -> CoreFunction {
        let arity = self.params.len();
        let patterns: Vec<_> = self.params.iter().map(|p| p.name.clone()).collect();
        let clause = CoreFunctionClause {
            core_patterns: patterns
                .iter()
                .cloned()
                .map(CorePattern::Var)
                .map(Some)
                .collect(),
            patterns,
            pattern_proof_coverage: vec![CoreProofCoverage::RuntimeBoundary; arity],
            pattern_checked_preservation_evidence: vec![None; arity],
            guard: None,
            body: CoreExprSummary {
                kind: self.kind.into(),
                core_expr: Some(body),
                checked_preservation_evidence: None,
                proof_coverage: CoreProofCoverage::RuntimeBoundary,
                text: None,
                remote: None,
                operator: None,
                arity: 0,
                children: Vec::new(),
            },
        };
        CoreFunction {
            name: self.name,
            source: self.source.cloned(),
            public: false,
            receiver_method: false,
            receiver_mutable: false,
            receiver_command: false,
            trait_method: None,
            native_operation: None,
            generic_params: Vec::new(),
            generic_bounds: Vec::new(),
            arity,
            params: self.params,
            return_type: self.result.contract_text(),
            core_return_type: Some(self.result),
            clauses: vec![clause],
        }
    }
}

pub(super) fn parameter(name: String, ty: CoreType) -> CoreParam {
    CoreParam {
        name,
        ty: ty.contract_text(),
        core_ty: Some(ty),
    }
}
