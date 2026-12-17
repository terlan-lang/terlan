//! Bounded specialization of private higher-order application helpers.

use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{
    CoreExpr, CoreFunction, CoreLetBinding, CoreModule, CoreParam, CorePattern, CoreType,
};

use super::expression::free_variable_analysis::{visit_free_reads, FreeRead};
use super::LocalFunctionIdentity as FunctionIdentity;

/// Maximum private higher-order calls expanded in one module.
const MAX_HIGHER_ORDER_SPECIALIZATIONS: usize = 128;

/// One private higher-order function used as an AOT specialization template.
#[derive(Clone)]
struct HigherOrderHelper {
    /// Source function identity.
    identity: FunctionIdentity,
    /// Ordered source parameters.
    params: Vec<CoreParam>,
    /// Single direct-binding function body.
    body: CoreExpr,
    /// Parameters passed or returned as values rather than only invoked.
    value_parameters: HashSet<String>,
}

/// Stateful bounded module specialization pass.
struct HigherOrderSpecializer<'a> {
    /// Module name used by generated direct function references.
    module: String,
    /// Local callable identities, excluding lexical values at each call site.
    functions: HashSet<FunctionIdentity>,
    /// Names bound in the current function, lambda, or pattern scope.
    locals: HashSet<String>,
    /// Private higher-order specialization templates.
    helpers: HashMap<FunctionIdentity, HigherOrderHelper>,
    /// Active helper stack used to reject recursive expansion.
    active: Vec<FunctionIdentity>,
    /// Number of helper calls expanded in this module.
    expansions: usize,
    /// Monotonic identity for compiler-generated argument temporaries.
    temporary_ordinal: u64,
    /// Application-wide expansion budget shared with other specialization passes.
    budget: &'a mut super::specialization_budget::SpecializationBudget,
}

/// Specializes every reachable call to a private higher-order helper.
///
/// Public higher-order functions retain their owned-closure ABI. Private
/// helpers are removed after expansion. Recursive forwarding helpers use
/// the following call-site context pass to close the cycle instead.
#[cfg(test)]
pub(super) fn specialize_higher_order_helpers(core: &mut CoreModule) -> Result<(), String> {
    let mut budget = super::specialization_budget::SpecializationBudget::default();
    specialize_higher_order_helpers_with_budget(core, &mut budget, &Default::default())
}

/// Specializes private higher-order helpers under one application-wide budget.
pub(super) fn specialize_higher_order_helpers_with_budget(
    core: &mut CoreModule,
    budget: &mut super::specialization_budget::SpecializationBudget,
    qualified: &super::application::dynamic_targets::QualifiedReferences,
) -> Result<(), String> {
    let helpers = core
        .functions
        .iter()
        .filter(|function| {
            !function.public
                && !function.name.starts_with("$aot_generic_")
                && !function.name.starts_with("$aot_comprehension_")
                && has_function_parameter(function)
                && !qualified.contains(
                    &format!("{}.{}", core.module, function.name),
                    function.arity,
                )
                && !forwards_recursive_callbacks(function)
        })
        .map(higher_order_helper)
        .collect::<Result<HashMap<_, _>, _>>()?;
    if helpers.is_empty() {
        return Ok(());
    }
    let helper_identities = helpers.keys().cloned().collect::<HashSet<_>>();
    let mut specializer = HigherOrderSpecializer {
        module: core.module.clone(),
        functions: core
            .functions
            .iter()
            .map(|f| (f.name.clone(), f.arity))
            .collect(),
        locals: HashSet::new(),
        helpers,
        active: Vec::new(),
        expansions: 0,
        temporary_ordinal: 0,
        budget,
    };
    for function in &mut core.functions {
        if helper_identities.contains(&(function.name.clone(), function.arity)) {
            continue;
        }
        for clause in &mut function.clauses {
            specializer.locals = function.params.iter().map(|p| p.name.clone()).collect();
            for pattern in clause.core_patterns.iter().flatten() {
                specializer.bind_pattern(pattern);
            }
            if let Some(body) = &mut clause.body.core_expr {
                *body = specializer.rewrite(body)?;
            }
        }
    }
    for function in &core.functions {
        if helper_identities.contains(&(function.name.clone(), function.arity)) {
            continue;
        }
        for clause in &function.clauses {
            let Some(body) = &clause.body.core_expr else {
                continue;
            };
            let mut escaped = None;
            visit_free_reads(function, clause, body, |read| {
                if escaped.is_some() {
                    return;
                }
                match read {
                    FreeRead::Call(name, arity)
                        if helper_identities.contains(&(name.to_owned(), arity)) =>
                    {
                        escaped = Some(format!("{name}/{arity}"));
                    }
                    FreeRead::Value(name)
                        if helper_identities.iter().any(|(helper, _)| helper == name) =>
                    {
                        escaped = Some(name.to_owned());
                    }
                    _ => {}
                }
            });
            if let Some(helper) = escaped {
                return Err(format!(
                    "error[native_ir.higher_order_escape]: private higher-order helper `{helper}` remains reachable from `{}.{}/{}` after specialization",
                    core.module, function.name, function.arity
                ));
            }
        }
    }
    core.functions
        .retain(|function| !helper_identities.contains(&(function.name.clone(), function.arity)));
    Ok(())
}

impl HigherOrderSpecializer<'_> {
    /// Extends the current lexical scope with every name in a pattern.
    fn bind_pattern(&mut self, pattern: &CorePattern) {
        self.locals
            .extend(super::expression::free_variable_analysis::pattern_bound_names(pattern));
    }

    /// Rewrites one expression and recursively specializes helper calls.
    fn rewrite(&mut self, expr: &CoreExpr) -> Result<CoreExpr, String> {
        match expr {
            CoreExpr::Call {
                function,
                args,
                type_args,
            } => {
                let args = self.rewrite_many(args)?;
                let identity = (function.clone(), args.len());
                if !self.locals.contains(function) {
                    if let Some(helper) = self.helpers.get(&identity).cloned() {
                        return self.inline_helper(helper, args);
                    }
                }
                Ok(CoreExpr::Call {
                    type_args: type_args.clone(),
                    function: function.clone(),
                    args,
                })
            }
            CoreExpr::RemoteCall {
                module,
                function,
                args,
                type_args,
            } => Ok(CoreExpr::RemoteCall {
                type_args: type_args.clone(),
                module: module.clone(),
                function: function.clone(),
                args: self.rewrite_many(args)?,
            }),
            CoreExpr::ConstructorCall {
                type_args,
                constructor,
                constructor_identity,
                args,
            } => Ok(CoreExpr::ConstructorCall {
                type_args: type_args.clone(),
                constructor: constructor.clone(),
                constructor_identity: constructor_identity.clone(),
                args: self.rewrite_many(args)?,
            }),
            CoreExpr::Intrinsic(call) => {
                let mut call = call.clone();
                call.args = self.rewrite_many(&call.args)?;
                Ok(CoreExpr::Intrinsic(call))
            }
            CoreExpr::FunctionCall { callee, args } => Ok(CoreExpr::FunctionCall {
                callee: Box::new(self.rewrite(callee)?),
                args: self.rewrite_many(args)?,
            }),
            CoreExpr::Lam {
                params,
                parameter_types,
                body,
            } => {
                let outer = self.locals.clone();
                for pattern in params {
                    self.bind_pattern(pattern);
                }
                let body = self.rewrite(body)?;
                self.locals = outer;
                Ok(CoreExpr::Lam {
                    params: params.clone(),
                    parameter_types: parameter_types.clone(),
                    body: Box::new(body),
                })
            }
            CoreExpr::Cast { expr, target_type } => Ok(CoreExpr::Cast {
                expr: Box::new(self.rewrite(expr)?),
                target_type: target_type.clone(),
            }),
            CoreExpr::UnaryOp { operator, operand } => Ok(CoreExpr::UnaryOp {
                operator: operator.clone(),
                operand: Box::new(self.rewrite(operand)?),
            }),
            CoreExpr::BinaryOp {
                operator,
                left,
                right,
            } => Ok(CoreExpr::BinaryOp {
                operator: operator.clone(),
                left: Box::new(self.rewrite(left)?),
                right: Box::new(self.rewrite(right)?),
            }),
            CoreExpr::Let { bindings, body } => {
                let outer = self.locals.clone();
                let mut lowered = Vec::with_capacity(bindings.len());
                for binding in bindings {
                    let value = self.rewrite(&binding.value)?;
                    self.bind_pattern(&binding.pattern);
                    lowered.push(CoreLetBinding {
                        pattern: binding.pattern.clone(),
                        value,
                    });
                }
                let body = self.rewrite(body)?;
                self.locals = outer;
                Ok(CoreExpr::Let {
                    bindings: lowered,
                    body: Box::new(body),
                })
            }
            CoreExpr::If { clauses } => {
                let mut lowered = Vec::with_capacity(clauses.len());
                for clause in clauses {
                    let mut clause = clause.clone();
                    clause.condition = self.rewrite(&clause.condition)?;
                    clause.body = self.rewrite(&clause.body)?;
                    lowered.push(clause);
                }
                Ok(CoreExpr::If { clauses: lowered })
            }
            CoreExpr::Case { scrutinee, clauses } => {
                let mut lowered = Vec::with_capacity(clauses.len());
                for clause in clauses {
                    let mut clause = clause.clone();
                    let outer = self.locals.clone();
                    self.bind_pattern(&clause.pattern);
                    if let Some(guard) = &mut clause.guard {
                        *guard = self.rewrite(guard)?;
                    }
                    clause.body = self.rewrite(&clause.body)?;
                    self.locals = outer;
                    lowered.push(clause);
                }
                Ok(CoreExpr::Case {
                    scrutinee: Box::new(self.rewrite(scrutinee)?),
                    clauses: lowered,
                })
            }
            CoreExpr::Tuple(_)
            | CoreExpr::List(_)
            | CoreExpr::Array(_)
            | CoreExpr::ListCons { .. }
            | CoreExpr::Map(_)
            | CoreExpr::RecordConstruct { .. }
            | CoreExpr::RecordUpdate { .. }
            | CoreExpr::TemplateInstantiate { .. }
            | CoreExpr::FieldAccess { .. }
            | CoreExpr::RecordAccess { .. }
            | CoreExpr::Index { .. } => {
                let mut rebuilt = expr.clone();
                let mut result = Ok(());
                crate::terlan_typeck::visit_core_expr_children_mut(&mut rebuilt, &mut |child| {
                    if result.is_ok() {
                        result = self.rewrite(child).map(|rewritten| *child = rewritten);
                    }
                });
                result.map(|()| rebuilt)
            }
            _ => Ok(expr.clone()),
        }
    }

    /// Rewrites an ordered argument sequence.
    fn rewrite_many(&mut self, expressions: &[CoreExpr]) -> Result<Vec<CoreExpr>, String> {
        expressions
            .iter()
            .map(|expression| self.rewrite(expression))
            .collect()
    }

    /// Expands one helper call under the specialization budget.
    fn inline_helper(
        &mut self,
        helper: HigherOrderHelper,
        args: Vec<CoreExpr>,
    ) -> Result<CoreExpr, String> {
        if self.active.contains(&helper.identity) {
            return Err(format!(
                "error[native_ir.higher_order_recursion]: `{}/{}` recursively requires higher-order specialization",
                helper.identity.0, helper.identity.1
            ));
        }
        self.expansions = self.expansions.saturating_add(1);
        if self.expansions > MAX_HIGHER_ORDER_SPECIALIZATIONS {
            return Err(format!(
                "error[native_ir.specialization_limit]: higher-order specialization exceeds {MAX_HIGHER_ORDER_SPECIALIZATIONS} calls"
            ));
        }
        self.budget.reserve(
            super::specialization_budget::SpecializationKind::HigherOrder,
            &self.module,
            1,
        )?;
        if helper.params.len() != args.len() {
            return Err(format!(
                "error[native_ir.higher_order_arity]: `{}/{}` expected {} arguments but received {}",
                helper.identity.0,
                helper.identity.1,
                helper.params.len(),
                args.len()
            ));
        }
        let specialization = self.temporary_ordinal;
        self.temporary_ordinal = self.temporary_ordinal.saturating_add(1);
        let mut bindings = Vec::with_capacity(args.len() * 2);
        let mut temporaries = Vec::with_capacity(args.len());
        for (index, (parameter, argument)) in helper.params.iter().zip(args).enumerate() {
            let argument = if let Some(arity) = function_parameter_arity(parameter) {
                let argument =
                    self.resolve_callable_argument(argument, arity, specialization, index)?;
                if helper.value_parameters.contains(&parameter.name) {
                    CoreExpr::Cast {
                        expr: Box::new(argument),
                        target_type: parameter.core_ty.clone().expect("function parameter type"),
                    }
                } else {
                    argument
                }
            } else {
                argument
            };
            let temporary = format!("$native_hofn_{specialization}_arg_{index}");
            bindings.push(CoreLetBinding {
                pattern: CorePattern::Var(temporary.clone()),
                value: argument,
            });
            temporaries.push(temporary);
        }
        for (parameter, temporary) in helper.params.iter().zip(temporaries) {
            bindings.push(CoreLetBinding {
                pattern: CorePattern::Var(parameter.name.clone()),
                value: CoreExpr::Var(temporary),
            });
        }
        self.active.push(helper.identity.clone());
        let outer = self.locals.clone();
        self.locals = helper.params.iter().map(|p| p.name.clone()).collect();
        let body = self.rewrite(&helper.body);
        self.locals = outer;
        self.active.pop();
        Ok(CoreExpr::Let {
            bindings,
            body: Box::new(body?),
        })
    }

    /// Checks explicit callback arity while preserving lexical name resolution.
    fn resolve_callable_argument(
        &self,
        argument: CoreExpr,
        expected_arity: usize,
        specialization: u64,
        argument_index: usize,
    ) -> Result<CoreExpr, String> {
        match argument {
            CoreExpr::Lam { params, parameter_types, body } if params.len() == expected_arity => {
                Ok(CoreExpr::Lam { params, parameter_types, body })
            }
            CoreExpr::RemoteFunRef {
                module,
                function,
                arity,
            } if arity == expected_arity => Ok(CoreExpr::RemoteFunRef {
                module,
                function,
                arity,
            }),
            CoreExpr::Var(ref name) if self.locals.contains(name) => Ok(argument),
            // Checked computed callbacks remain values. The caller binds this
            // expression to one temporary before expanding the helper, so a
            // factory is evaluated once in argument order, not per invocation.
            CoreExpr::Call { .. }
            | CoreExpr::RemoteCall { .. }
            | CoreExpr::FunctionCall { .. }
            | CoreExpr::Let { .. }
            | CoreExpr::If { .. }
            | CoreExpr::Case { .. }
            | CoreExpr::Cast { .. }
            | CoreExpr::FieldAccess { .. }
            | CoreExpr::RecordAccess { .. }
            | CoreExpr::Intrinsic(_) => Ok(argument),
            CoreExpr::Var(function) if self.functions.contains(&(function.clone(), expected_arity)) => {
                let params = (0..expected_arity)
                    .map(|index| format!("$native_hofn_{specialization}_callback_{argument_index}_{index}"))
                    .collect::<Vec<_>>();
                Ok(CoreExpr::Lam {
                    parameter_types: Vec::new(),
                    params: params.iter().cloned().map(CorePattern::Var).collect(),
                    body: Box::new(CoreExpr::Call {
                        type_args: Vec::new(), function,
                        args: params.into_iter().map(CoreExpr::Var).collect(),
                    }),
                })
            }
            CoreExpr::Lam { params, .. } => Err(format!(
                "error[native_ir.higher_order_callback_arity]: callback expected {expected_arity} parameters but received {}",
                params.len()
            )),
            CoreExpr::RemoteFunRef { arity, .. } => Err(format!(
                "error[native_ir.higher_order_callback_arity]: function reference expected arity {expected_arity} but declared {arity}"
            )),
            _ => Err(format!(
                "error[native_ir.higher_order_argument]: argument {argument_index} to a function parameter is not statically callable in module `{}`",
                self.module
            )),
        }
    }
}

/// Builds one validated private helper specialization template.
fn higher_order_helper(
    function: &CoreFunction,
) -> Result<(FunctionIdentity, HigherOrderHelper), String> {
    let [clause] = function.clauses.as_slice() else {
        return Err(helper_shape_error(function));
    };
    if clause.guard.is_some()
        || clause.core_patterns.len() != function.params.len()
        || !clause
            .core_patterns
            .iter()
            .zip(&function.params)
            .all(|(pattern, parameter)| {
                matches!(pattern, Some(CorePattern::Var(name)) if name == &parameter.name)
            })
    {
        return Err(helper_shape_error(function));
    }
    let body = clause
        .body
        .core_expr
        .clone()
        .ok_or_else(|| helper_shape_error(function))?;
    let identity = (function.name.clone(), function.arity);
    // Reuse lexical free-variable analysis, excluding invocation-only uses.
    // A callback forwarded to another function must retain an owned value;
    // a callback used only as a callee remains eligible for static inlining.
    let mut value_uses = body.clone();
    preserve_captured_callable_uses(&mut value_uses, false);
    let value_parameters = super::free_variables(&value_uses);
    Ok((
        identity.clone(),
        HigherOrderHelper {
            identity,
            params: function.params.clone(),
            body,
            value_parameters,
        },
    ))
}

/// Keeps invocation uses inside closures visible to lexical capture analysis.
/// Checked local calls can use either call representation. This analysis-only
/// copy exposes their callee as a variable so shadowing is handled normally.
pub(super) fn preserve_captured_callable_uses(expr: &mut CoreExpr, inside_closure: bool) {
    let inside_closure = inside_closure || matches!(expr, CoreExpr::Lam { .. });
    if inside_closure {
        if let CoreExpr::Call { function, args, .. } = expr {
            *expr = CoreExpr::FunctionCall {
                callee: Box::new(CoreExpr::Var(function.clone())),
                args: std::mem::take(args),
            };
        }
    } else if let CoreExpr::FunctionCall { callee, .. } = expr {
        if matches!(callee.as_ref(), CoreExpr::Var(_)) {
            **callee = CoreExpr::Atom("Unit".into());
        }
    }
    crate::terlan_typeck::visit_core_expr_children_mut(expr, &mut |child| {
        preserve_captured_callable_uses(child, inside_closure);
    });
}

/// Produces the stable unsupported-helper-shape diagnostic.
fn helper_shape_error(function: &CoreFunction) -> String {
    format!(
        "error[native_ir.higher_order_helper_shape]: private helper `{}/{}` must have one unguarded variable-binding clause",
        function.name, function.arity
    )
}

/// Leave self-calls that pass through every callback to the bounded context
/// specializer. The generated clone can call itself with the same closure ABI.
fn forwards_recursive_callbacks(helper: &CoreFunction) -> bool {
    let mut recursive = false;
    let mut forwarded = true;
    for clause in &helper.clauses {
        let Some(body) = &clause.body.core_expr else {
            continue;
        };
        super::application::dynamic_targets::walk_expressions(body, &mut |expr| {
            if let CoreExpr::Call { function, args, .. } = expr {
                if *function == helper.name && args.len() == helper.arity {
                    recursive = true;
                    forwarded &= helper.params.iter().zip(args).all(|(param, argument)| {
                        !function_parameter_arity_is_some(param)
                            || matches!(argument, CoreExpr::Var(name) if *name == param.name)
                    });
                }
            }
        });
    }
    recursive && forwarded
}

/// Reports whether one function accepts at least one function value.
fn has_function_parameter(function: &CoreFunction) -> bool {
    function.params.iter().any(function_parameter_arity_is_some)
}

/// Adapter used by iterator predicates over function parameters.
fn function_parameter_arity_is_some(parameter: &CoreParam) -> bool {
    function_parameter_arity(parameter).is_some()
}

/// Returns the callback arity carried by one function parameter.
fn function_parameter_arity(parameter: &CoreParam) -> Option<usize> {
    match parameter.core_ty.as_ref() {
        Some(CoreType::Arrow { params, .. }) => Some(params.len()),
        _ => None,
    }
}
