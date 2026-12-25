//! Cut long sequential matches at their typed success edges. Later passes
//! recursively inspect the retained cases even when scalar normalization
//! can walk a chain iteratively. Never cut ordinary case arms or move exits.

use super::{bind_pattern_types_with_templates, infer_type, lambda_type_scope, CallableTemplates};
use crate::compiler::native_ir::expression::free_variable_analysis::{
    bind_pattern, lexical_captures,
};
use crate::terlan_typeck::{
    visit_core_expr_children_mut, CoreExpr, CoreExprSummary, CoreFunction, CoreFunctionClause,
    CoreFunctionSource, CoreModule, CoreParam, CorePattern, CoreProofCoverage, CoreType,
};
use std::collections::{HashMap, HashSet};

/// Lexical scope is known even before every binding has a concrete layout.
#[derive(Clone, Default)]
struct Scope {
    bindings: HashSet<String>,
    types: HashMap<String, CoreType>,
}

// Generated matches share the stack with enclosing expressions and each
// binding's own calls. Leave room for both on a default Rust worker stack.
// This controls helper size only. Explicit case depth is checked separately.
const BINDINGS_PER_CONTINUATION: usize = 16;

/// Use the checked application catalog before template and list lowering.
/// Collect downstream work during the mandatory binding scan, including
/// generated continuations. Splitting can move a subtree to a helper, so the
/// original function's summary is conservative and each helper gets its own.
pub(in crate::compiler::native_ir) fn prepare<W: Default>(
    core: &mut CoreModule,
    templates: &CallableTemplates,
    mut observe: impl FnMut(&mut W, &CoreExpr),
) -> Vec<W> {
    let mut work = Vec::with_capacity(core.functions.len());
    let mut cursor = 0;
    while cursor < core.functions.len() {
        let function = &mut core.functions[cursor];
        let mut helpers = Vec::new();
        let mut summary = W::default();
        let generics = function.generic_parameter_names();
        for clause in &mut function.clauses {
            let Some(body) = clause.body.core_expr.as_mut() else {
                continue;
            };
            let mut steps = 0;
            crate::terlan_typeck::visit_core_expr_mut(body, &mut |e| {
                observe(&mut summary, e);
                if matches!(e, CoreExpr::Case { clauses, .. } if clauses.first().is_some_and(|c| c.binding_success))
                {
                    steps += 1;
                }
            });
            if steps <= BINDINGS_PER_CONTINUATION {
                continue;
            }
            let mut context = Context {
                owner: cursor,
                generics: &generics,
                bounds: &function.generic_bounds,
                source: function.source.clone(),
                module: &core.module,
                templates,
                helpers: &mut helpers,
            };
            let mut scope = Scope::default();
            for (index, param) in function.params.iter().enumerate() {
                scope.bindings.insert(param.name.clone());
                if let Some(ty) = &param.core_ty {
                    scope.types.insert(param.name.clone(), ty.clone());
                }
                if let Some(Some(pattern)) = clause.core_patterns.get(index) {
                    context.bind(pattern, param.core_ty.as_ref(), &mut scope);
                }
            }
            context.walk(body, &scope, 0);
        }
        work.push(summary);
        core.functions.extend(helpers);
        cursor += 1;
    }
    work
}

struct Context<'a> {
    owner: usize,
    generics: &'a [String],
    bounds: &'a [CoreType],
    source: Option<CoreFunctionSource>,
    module: &'a str,
    templates: &'a CallableTemplates,
    helpers: &'a mut Vec<CoreFunction>,
}

impl Context<'_> {
    fn bind(&self, pattern: &CorePattern, ty: Option<&CoreType>, scope: &mut Scope) {
        pattern.visit_bindings(|name, _| {
            scope.types.remove(name);
            scope.bindings.insert(name.to_owned());
        });
        if let Some(ty) = ty {
            bind_pattern_types_with_templates(
                pattern,
                ty,
                &mut scope.types,
                self.templates,
                self.module,
            );
        }
    }

    fn walk(&mut self, expr: &mut CoreExpr, scope: &Scope, depth: usize) {
        match expr {
            CoreExpr::Case { scrutinee, clauses } => {
                let ty = infer_type(scrutinee, &scope.types, self.templates, self.module);
                self.walk(scrutinee, scope, depth);
                for clause in clauses {
                    let mut locals = scope.clone();
                    self.bind(&clause.pattern, ty.as_ref(), &mut locals);
                    if let Some(guard) = &mut clause.guard {
                        self.walk(guard, &locals, depth);
                    }
                    let next = depth + usize::from(clause.binding_success);
                    if clause.binding_success
                        && next >= BINDINGS_PER_CONTINUATION
                        && continues(&clause.body)
                        && self.split(&mut clause.body, &locals)
                    {
                        continue;
                    }
                    self.walk(&mut clause.body, &locals, next);
                }
            }
            CoreExpr::Let { bindings, body } => {
                let mut locals = scope.clone();
                for binding in bindings {
                    let ty = infer_type(&binding.value, &locals.types, self.templates, self.module);
                    self.walk(&mut binding.value, &locals, depth);
                    self.bind(&binding.pattern, ty.as_ref(), &mut locals);
                }
                self.walk(body, &locals, depth);
            }
            CoreExpr::Lam {
                params,
                parameter_types,
                body,
            } => {
                let mut bindings = scope.bindings.clone();
                for pattern in params.iter() {
                    bind_pattern(pattern, &mut bindings);
                }
                let types = lambda_type_scope(params, parameter_types, &scope.types);
                self.walk(body, &Scope { bindings, types }, depth);
            }
            CoreExpr::ListComprehension {
                expr,
                generators,
                guards,
                ..
            } => {
                let mut locals = scope.clone();
                for generator in generators {
                    let source = infer_type(
                        &generator.source,
                        &locals.types,
                        self.templates,
                        self.module,
                    );
                    self.walk(&mut generator.source, &locals, depth);
                    bind_pattern(&generator.pattern, &mut locals.bindings);
                    super::super::collection_intrinsic_specialization::bind_generator(
                        &generator.pattern,
                        source.as_ref(),
                        &mut locals.types,
                    );
                }
                for guard in guards {
                    self.walk(guard, &locals, depth);
                }
                self.walk(expr, &locals, depth);
            }
            _ => visit_core_expr_children_mut(expr, &mut |child| self.walk(child, scope, depth)),
        }
    }

    /// The continuation is a private worklist entry, never a new source root.
    /// Pass only live values, with deterministic argument order.
    fn split(&mut self, tail: &mut CoreExpr, scope: &Scope) -> bool {
        let module = self.module;
        let templates = self.templates;
        let Some(result) = infer_type(tail, &scope.types, templates, module) else {
            // A later binding may close the result. Leave unresolved expressions
            // under the ordinary traversal limit, never invent a dynamic ABI.
            return false;
        };
        let names = lexical_captures(tail, &scope.bindings);
        let mut params = Vec::with_capacity(names.len());
        for name in &names {
            // Defer this split if a live local still needs collection or
            // template lowering. Never assign it a guessed representation.
            let Some(ty) = scope.types.get(name) else {
                return false;
            };
            params.push(CoreParam {
                name: name.clone(),
                ty: ty.contract_text(),
                core_ty: Some(ty.clone()),
            });
        }
        let name = format!("$aot_when_{}_{}", self.owner, self.helpers.len());
        let call = CoreExpr::Call {
            function: name.clone(),
            type_args: self.generics.iter().cloned().map(CoreType::Named).collect(),
            args: names.iter().cloned().map(CoreExpr::Var).collect(),
        };
        let continuation = std::mem::replace(tail, call);
        self.helpers.push(CoreFunction {
            name,
            source: self.source.clone(),
            public: false,
            receiver_method: false,
            receiver_command: false,
            receiver_mutable: false,
            trait_method: None,
            native_operation: None,
            generic_params: self.generics.to_vec(),
            generic_bounds: self.bounds.to_vec(),
            arity: params.len(),
            params,
            return_type: result.contract_text(),
            core_return_type: Some(result),
            clauses: vec![continuation_clause(
                names,
                continuation,
                CoreProofCoverage::Partial,
            )],
        });
        true
    }
}

fn continues(mut expr: &CoreExpr) -> bool {
    while let CoreExpr::Let { body, .. } = expr {
        expr = body;
    }
    matches!(expr,CoreExpr::Case {clauses,..} if clauses.first().is_some_and(|c| c.binding_success))
}

fn continuation_clause(
    names: Vec<String>,
    body: CoreExpr,
    proof_coverage: CoreProofCoverage,
) -> CoreFunctionClause {
    CoreFunctionClause {
        core_patterns: names
            .iter()
            .cloned()
            .map(CorePattern::Var)
            .map(Some)
            .collect(),
        pattern_proof_coverage: vec![CoreProofCoverage::LeanCovered; names.len()],
        pattern_checked_preservation_evidence: vec![None; names.len()],
        patterns: names,
        guard: None,
        body: CoreExprSummary {
            kind: "native-binding-continuation".into(),
            core_expr: Some(body),
            proof_coverage,
            checked_preservation_evidence: None,
            text: None,
            remote: None,
            operator: None,
            arity: 0,
            children: Vec::new(),
        },
    }
}
