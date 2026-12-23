//! Compile-time calls use the same checked termination analysis as runtime calls.

use super::core_proof::core_function_clause_summary;
use super::*;
use std::collections::HashMap;

/// One declaration shared by the evaluator and its proof-only CoreIR view.
#[derive(Clone, Debug)]
pub(crate) struct ConstFunction {
    /// Canonical declaration name, qualified for imported providers.
    pub(crate) identity: String,
    /// Names and declared types in argument order.
    pub(crate) params: Vec<(String, String)>,
    pub(crate) return_type: String,
    pub(crate) body: SyntaxExprOutput,
}

impl ConstFunction {
    pub(crate) fn owner(&self) -> Option<&str> {
        self.identity.rsplit_once('.').map(|(owner, _)| owner)
    }

    /// Imported bodies cannot capture declarations in their consumer.
    pub(crate) fn qualify(owner: Option<&str>, name: &str) -> String {
        match owner {
            Some(owner) if !name.contains('.') => format!("{owner}.{name}"),
            _ => name.to_owned(),
        }
    }

    fn proof_function(&self, visible: &HashMap<(String, usize), Self>) -> CoreFunction {
        let clause = SyntaxFunctionClauseOutput {
            patterns: self
                .params
                .iter()
                .map(|(name, _)| SyntaxPatternOutput {
                    span: None,
                    expanded_from: Vec::new(),
                    kind: SyntaxPatternKind::Var,
                    arity: 0,
                    text: Some(name.clone()),
                    children: Vec::new(),
                    fields: Vec::new(),
                })
                .collect(),
            guard: None,
            body: self.body.clone(),
            has_guard: false,
            span: self.body.span,
        };
        // Any call through a parameter is indirect, regardless of a same-named import.
        let locals = self.params.iter().map(|(name, _)| name.clone()).collect();
        let mut summary = core_function_clause_summary(&clause, &HashMap::new(), &locals);
        if let Some(body) = &mut summary.body.core_expr {
            visit_core_expr_mut(body, &mut |expr| {
                let (name, args, type_args) = match expr {
                    CoreExpr::Call {
                        function,
                        args,
                        type_args,
                    } => (Self::qualify(self.owner(), function), args, type_args),
                    CoreExpr::RemoteCall {
                        module,
                        function,
                        args,
                        type_args,
                    } => (format!("{module}.{function}"), args, type_args),
                    _ => return,
                };
                // Use the exact lookup key even for missing providers. Falling
                // back to the bare name could certify an unrelated local body.
                let function = visible
                    .get(&(name.clone(), args.len()))
                    .map_or(name, |callee| callee.identity.clone());
                *expr = CoreExpr::Call {
                    function,
                    args: std::mem::take(args),
                    type_args: std::mem::take(type_args),
                };
            });
        }
        CoreFunction {
            receiver_method: false,
            receiver_mutable: false,
            receiver_command: false,
            trait_method: None,
            source: None,
            name: self.identity.clone(),
            arity: self.params.len(),
            public: false,
            generic_params: Vec::new(),
            generic_bounds: Vec::new(),
            native_operation: None,
            params: self
                .params
                .iter()
                .map(|(name, ty)| CoreParam {
                    name: name.clone(),
                    ty: ty.clone(),
                    core_ty: core_type_from_text(ty),
                })
                .collect(),
            return_type: self.return_type.clone(),
            core_return_type: core_type_from_text(&self.return_type),
            clauses: vec![summary],
        }
    }
}

/// Recompute evidence from the actual typed bodies, once per declaration.
/// Aliases are lookup keys only. No provider-supplied proof flag is trusted.
pub(crate) fn core_const_function_termination_evidence(
    visible: &HashMap<(String, usize), ConstFunction>,
) -> CoreTerminationEvidence {
    let mut functions = visible
        .iter()
        .filter(|((name, _), function)| name == &function.identity)
        .map(|(_, function)| function.proof_function(visible))
        .collect::<Vec<_>>();
    functions.sort_by(|a, b| (&a.name, a.arity).cmp(&(&b.name, b.arity)));
    // Every call has already been resolved in its original lexical module.
    analyze_core_function_termination("", &functions, &[])
}

/// Check an unevaluated boolean operand in a scope containing only constant
/// bindings. The ordinary expression checker still rejects ill-typed operands.
pub(crate) fn check_const_boolean_operand(
    expr: &SyntaxExprOutput,
    values: impl Iterator<Item = (String, String)>,
    functions: &HashMap<(String, usize), ConstFunction>,
    owner: Option<&str>,
) -> bool {
    let parse = |text: &str| parse_type_expr(text, &HashSet::new(), &mut HashMap::new(), &mut 0);
    let mut signatures = HashMap::new();
    for ((name, arity), function) in functions {
        let name = match owner {
            Some(module) if function.owner() == Some(module) => {
                function.identity.rsplit('.').next().unwrap_or(name)
            }
            Some(_) => continue,
            None => name,
        };
        let Some(params) = function
            .params
            .iter()
            .map(|(_, ty)| parse(ty))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        if let Some(ret) = parse(&function.return_type) {
            signatures.insert(
                (name.to_owned(), *arity),
                vec![FunctionScheme {
                    skip_inference: vec![false; *arity],
                    params,
                    ret,
                    generic_params: Vec::new(),
                    bounds: Vec::new(),
                }],
            );
        }
    }
    let mut locals = HashMap::new();
    for (name, ty) in values {
        if let Some(ty) = parse(&ty) {
            locals.insert(name, ty);
        }
    }
    expression_context::with_const_context(&signatures, |ctx| {
        let mut errors = Vec::new();
        let mut subst = HashMap::new();
        let ty = expression::infer_syntax_expr(expr, &locals, ctx, &mut subst, &mut errors);
        errors.is_empty() && matches!(apply_subst(&ty, &subst), Type::Bool | Type::LiteralBool(_))
    })
}
