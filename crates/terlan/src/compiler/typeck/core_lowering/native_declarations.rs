//! Native declarations acquire a typed implementation directly in CoreIR.

use super::*;

pub(super) fn materialize(module: &str, function: &mut CoreFunction) {
    let Some(return_type) = function.core_return_type.clone() else {
        return;
    };
    let names = function
        .params
        .iter()
        .map(|parameter| parameter.name.clone())
        .collect::<Vec<_>>();
    let args = names.iter().cloned().map(CoreExpr::Var).collect::<Vec<_>>();
    let expression = if let Some(mut intrinsic) =
        super::super::core_intrinsic_lowering::core_intrinsic_expr_from_parts(
            module,
            &function.name,
            args.clone(),
            Span::new(0, 0),
        ) {
        // Compiler-owned primitives have executable bodies even when reached
        // through a source constructor or conversion trait. Preserve the typed
        // declaration's generic result instead of its placeholder source body.
        if let CoreExpr::Intrinsic(call) = &mut intrinsic {
            call.return_type = return_type;
        }
        intrinsic
    } else {
        let Some(operation) = &function.native_operation else {
            return;
        };
        if !function.clauses.is_empty() {
            return;
        }
        let Some(parameter_types) = function
            .params
            .iter()
            .map(|parameter| parameter.core_ty.clone())
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        CoreExpr::Intrinsic(CoreIntrinsicCall {
            id: CoreIntrinsicId::NativeOperation {
                operation: operation.clone(),
                parameter_types,
            },
            args,
            return_type,
            effects: CoreEffectSet {
                effects: vec!["native-package".into()],
            },
            span: Span::new(0, 0),
        })
    };
    function.clauses = vec![CoreFunctionClause {
        patterns: names.clone(),
        core_patterns: names
            .iter()
            .map(|name| Some(CorePattern::Var(name.clone())))
            .collect(),
        pattern_proof_coverage: vec![CoreProofCoverage::LeanCovered; names.len()],
        pattern_checked_preservation_evidence: vec![None; names.len()],
        guard: None,
        body: CoreExprSummary {
            kind: "NativeOperation".into(),
            core_expr: Some(expression),
            checked_preservation_evidence: None,
            proof_coverage: CoreProofCoverage::ProofModelRequired,
            text: None,
            remote: None,
            operator: None,
            arity: function.arity,
            children: Vec::new(),
        },
    }];
}
