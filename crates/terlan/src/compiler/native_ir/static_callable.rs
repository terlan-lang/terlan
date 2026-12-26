//! Elimination of statically known non-escaping function values.

use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{CoreExpr, CoreLetBinding, CorePattern, CoreType};

use super::expression::free_variables;

#[path = "static_callable/preflight.rs"]
mod preflight;
mod renaming;
use renaming::bind_static_pattern;
pub(super) use renaming::{
    protect_suspending_scopes, rename_free_variables, resolve_named_values, resolve_open_aliases,
};

/// Maximum number of function-value applications expanded in one expression.
const MAX_STATIC_CALL_EXPANSIONS: usize = 128;

/// Maximum number of lexical values captured by one statically erased closure.
const MAX_STATIC_CLOSURE_CAPTURES: usize = 64;

/// One function value whose runtime allocation can be erased safely.
#[derive(Clone, Debug, Eq, PartialEq)]
enum StaticCallable {
    /// Lambda with variable parameters and a lexical body.
    Lambda {
        /// Ordered lambda parameter names.
        params: Vec<String>,
        /// Explicit types retained if a static binding ultimately escapes.
        parameter_types: Vec<Option<CoreType>>,
        /// Body after outer static callables have been normalized.
        body: Box<CoreExpr>,
    },
    /// Qualified function identity produced by backend CoreIR.
    Remote {
        /// Qualified native application symbol.
        function: String,
        /// Required call arity.
        arity: usize,
    },
}

const LOCAL_ARGUMENT: &str = "$native_local_argument_";

/// A source annotation guides receiver and overload selection. Open
/// parameters have no conversion of their own. Recover the argument's
/// storage witness only for the binding created by this normalizer.
pub(super) fn select_argument_storage(binding: &mut CoreLetBinding) {
    if !matches!(&binding.pattern,CorePattern::Var(name) if name.starts_with(LOCAL_ARGUMENT)) {
        return;
    }
    if let CoreExpr::Cast {
        expr,
        target_type: CoreType::Term | CoreType::Dynamic,
    } = &mut binding.value
    {
        binding.value = std::mem::replace(expr.as_mut(), CoreExpr::Int(0));
    }
}

/// Stateful bounded static-callable normalizer.
struct StaticCallableNormalizer<'a> {
    /// Local bindings with fully visible non-escaping invocations.
    early: Option<HashSet<String>>,
    /// Monotonic identity for deterministic compiler-generated capture locals.
    capture_ordinal: u64,
    /// Number of static calls expanded in the current function body.
    expansions: usize,
    /// Canonical module that owns the current function body.
    module: &'a str,
    /// Application-wide expansion budget shared with other specialization passes.
    budget: &'a mut super::specialization_budget::SpecializationBudget,
}

/// Erases non-escaping statically known function values from one CoreIR body.
///
/// Lambda bindings snapshot lexical captures into compiler-generated locals.
/// Invocation then becomes ordinary CoreIR `Let` control, preserving argument
/// order and parameter shadowing without adding a runtime closure ABI.
#[cfg(test)]
pub(super) fn normalize_static_callables(expr: &CoreExpr) -> Result<CoreExpr, String> {
    let mut budget = super::specialization_budget::SpecializationBudget::default();
    let mut output = expr.clone();
    normalize_expression(&mut output, "<expression>", &mut budget, false, 0)?;
    Ok(output)
}

/// The final pass can still encounter immediate calls and generated
/// applications. Give each specialized copy the remaining allowance of
/// its original clause, independent of symbol renaming and pruning.
#[derive(Default)]
pub(super) struct LocalExpansions {
    counts: HashMap<(String, String, usize, usize), usize>,
}

impl LocalExpansions {
    pub(super) fn expose(
        &mut self,
        core: &mut crate::terlan_typeck::CoreModule,
        budget: &mut super::specialization_budget::SpecializationBudget,
    ) -> Result<(), String> {
        for function in &mut core.functions {
            for (index, clause) in function.clauses.iter_mut().enumerate() {
                let Some(expr) = clause.body.core_expr.as_mut() else {
                    continue;
                };
                let used = normalize_expression(expr, &core.module, budget, true, 0)?;
                if used == 0 {
                    continue;
                }
                if let Some(source) = &function.source {
                    self.counts.insert(
                        (
                            source.module.clone(),
                            source.runtime_name(),
                            source.arity,
                            index,
                        ),
                        used,
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn finish(
        &self,
        core: &mut crate::terlan_typeck::CoreModule,
        budget: &mut super::specialization_budget::SpecializationBudget,
    ) -> Result<(), String> {
        for function in &mut core.functions {
            for (index, clause) in function.clauses.iter_mut().enumerate() {
                let Some(expr) = clause.body.core_expr.as_mut() else {
                    continue;
                };
                let used = function
                    .source
                    .as_ref()
                    .filter(|_| !self.counts.is_empty())
                    .and_then(|source| {
                        self.counts.get(&(
                            source.module.clone(),
                            source.runtime_name(),
                            source.arity,
                            index,
                        ))
                    })
                    .copied()
                    .unwrap_or_default();
                normalize_expression(expr, &core.module, budget, false, used)?;
            }
        }
        Ok(())
    }
}

fn normalize_expression(
    expr: &mut CoreExpr,
    module: &str,
    budget: &mut super::specialization_budget::SpecializationBudget,
    before_specialization: bool,
    expansions: usize,
) -> Result<usize, String> {
    let early = preflight::inspect(expr, before_specialization)?;
    if before_specialization && early.is_none() {
        return Ok(expansions);
    }
    let coverage = super::lowering_coverage::expression_coverage(expr);
    debug_assert!(!coverage.node.is_empty());
    let mut normalizer = StaticCallableNormalizer {
        early,
        capture_ordinal: 0,
        expansions,
        module,
        budget,
    };
    *expr = normalizer.rewrite(expr, &HashMap::new())?;
    Ok(normalizer.expansions)
}

impl StaticCallableNormalizer<'_> {
    /// Rewrites one expression under the statically known callable scope.
    fn rewrite(
        &mut self,
        expr: &CoreExpr,
        callables: &HashMap<String, StaticCallable>,
    ) -> Result<CoreExpr, String> {
        match expr {
            CoreExpr::Tuple(items) => Ok(CoreExpr::Tuple(self.rewrite_many(items, callables)?)),
            CoreExpr::List(items) => Ok(CoreExpr::List(self.rewrite_many(items, callables)?)),
            CoreExpr::Array(items) => Ok(CoreExpr::Array(self.rewrite_many(items, callables)?)),
            CoreExpr::ListCons { head, tail } => Ok(CoreExpr::ListCons {
                head: Box::new(self.rewrite(head, callables)?),
                tail: Box::new(self.rewrite(tail, callables)?),
            }),
            CoreExpr::Index { base, index } => Ok(CoreExpr::Index {
                base: Box::new(self.rewrite(base, callables)?),
                index: Box::new(self.rewrite(index, callables)?),
            }),
            CoreExpr::ListComprehension {
                expr,
                generators,
                guards,
                lift,
            } => {
                let mut scope = callables.clone();
                let mut lowered_generators = Vec::with_capacity(generators.len());
                for generator in generators {
                    let mut generator = generator.clone();
                    generator.source = self.rewrite(&generator.source, &scope)?;
                    remove_pattern_callables(&generator.pattern, &mut scope);
                    lowered_generators.push(generator);
                }
                Ok(CoreExpr::ListComprehension {
                    expr: Box::new(self.rewrite(expr, &scope)?),
                    generators: lowered_generators,
                    guards: self.rewrite_many(guards, &scope)?,
                    lift: lift.clone(),
                })
            }
            CoreExpr::Map(fields) => Ok(CoreExpr::Map(self.rewrite_map_fields(fields, callables)?)),
            CoreExpr::Call {
                function,
                args,
                type_args,
            } => {
                if let Some(callable) = callables.get(function) {
                    return self.rewrite_function_call(callable.clone(), args, callables);
                }
                Ok(CoreExpr::Call {
                    type_args: if self.early.is_some() {
                        type_args.clone()
                    } else {
                        Vec::new()
                    },
                    function: function.clone(),
                    args: self.rewrite_many(args, callables)?,
                })
            }
            CoreExpr::RemoteCall {
                module,
                function,
                args,
                type_args,
            } => Ok(CoreExpr::RemoteCall {
                type_args: if self.early.is_some() {
                    type_args.clone()
                } else {
                    Vec::new()
                },
                module: module.clone(),
                function: function.clone(),
                args: self.rewrite_many(args, callables)?,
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
                args: self.rewrite_many(args, callables)?,
            }),
            CoreExpr::Intrinsic(call) => {
                let mut call = call.clone();
                call.args = self.rewrite_many(&call.args, callables)?;
                Ok(CoreExpr::Intrinsic(call))
            }
            CoreExpr::MutableReceiverCall {
                receiver,
                method,
                target,
                type_args,
                args,
                effects,
            } => Ok(CoreExpr::MutableReceiverCall {
                receiver: Box::new(self.rewrite(receiver, callables)?),
                method: method.clone(),
                target: target.clone(),
                type_args: type_args.clone(),
                args: self.rewrite_many(args, callables)?,
                effects: effects.clone(),
            }),
            CoreExpr::RecordConstruct { name, fields } => Ok(CoreExpr::RecordConstruct {
                name: name.clone(),
                fields: self.rewrite_record_fields(fields, callables)?,
            }),
            CoreExpr::TemplateInstantiate { name, fields } => Ok(CoreExpr::TemplateInstantiate {
                name: name.clone(),
                fields: self.rewrite_record_fields(fields, callables)?,
            }),
            CoreExpr::RecordUpdate { base, name, fields } => Ok(CoreExpr::RecordUpdate {
                base: Box::new(self.rewrite(base, callables)?),
                name: name.clone(),
                fields: self.rewrite_record_fields(fields, callables)?,
            }),
            CoreExpr::FieldAccess { base, field } => Ok(CoreExpr::FieldAccess {
                base: Box::new(self.rewrite(base, callables)?),
                field: field.clone(),
            }),
            CoreExpr::RecordAccess { base, name, field } => Ok(CoreExpr::RecordAccess {
                base: Box::new(self.rewrite(base, callables)?),
                name: name.clone(),
                field: field.clone(),
            }),
            CoreExpr::ConstructorChain {
                type_args,
                base,
                base_constructor_identity,
                args,
                record,
            } => Ok(CoreExpr::ConstructorChain {
                type_args: type_args.clone(),
                base: base.clone(),
                base_constructor_identity: base_constructor_identity.clone(),
                args: self.rewrite_many(args, callables)?,
                record: Box::new(self.rewrite(record, callables)?),
            }),
            CoreExpr::UnaryOp { operator, operand } => Ok(CoreExpr::UnaryOp {
                operator: operator.clone(),
                operand: Box::new(self.rewrite(operand, callables)?),
            }),
            CoreExpr::BinaryOp {
                operator,
                left,
                right,
            } => Ok(CoreExpr::BinaryOp {
                operator: operator.clone(),
                left: Box::new(self.rewrite(left, callables)?),
                right: Box::new(self.rewrite(right, callables)?),
            }),
            CoreExpr::Let { bindings, body } => self.rewrite_let(bindings, body, callables),
            CoreExpr::If { clauses } => {
                let mut lowered = Vec::with_capacity(clauses.len());
                for clause in clauses {
                    let mut clause = clause.clone();
                    clause.condition = self.rewrite(&clause.condition, callables)?;
                    clause.body = self.rewrite(&clause.body, callables)?;
                    lowered.push(clause);
                }
                Ok(CoreExpr::If { clauses: lowered })
            }
            CoreExpr::Case { scrutinee, clauses } => Ok(CoreExpr::Case {
                scrutinee: Box::new(self.rewrite(scrutinee, callables)?),
                clauses: self.rewrite_case_clauses(clauses, callables)?,
            }),
            CoreExpr::Try {
                body,
                of_clauses,
                catch_clauses,
                after_clause,
            } => {
                let after_clause = after_clause
                    .as_ref()
                    .map(|after| {
                        let mut after = after.clone();
                        after.trigger = Box::new(self.rewrite(&after.trigger, callables)?);
                        after.body = Box::new(self.rewrite(&after.body, callables)?);
                        Ok::<_, String>(after)
                    })
                    .transpose()?;
                Ok(CoreExpr::Try {
                    body: Box::new(self.rewrite(body, callables)?),
                    of_clauses: self.rewrite_case_clauses(of_clauses, callables)?,
                    catch_clauses: self.rewrite_case_clauses(catch_clauses, callables)?,
                    after_clause,
                })
            }
            CoreExpr::FunctionCall { callee, args } => {
                // Resolving a lambda normalizes its body and spends the
                // expansion budget. Pass that result through exactly once.
                if self.early.is_none()
                    || matches!(callee.as_ref(), CoreExpr::Var(_))
                    || preflight::simple_lambda(callee)
                {
                    if let Some(callable) = self.static_callable(callee, callables)? {
                        return self.rewrite_function_call(callable, args, callables);
                    }
                }
                Ok(CoreExpr::FunctionCall {
                    callee: Box::new(self.rewrite(callee, callables)?),
                    args: self.rewrite_many(args, callables)?,
                })
            }
            CoreExpr::Cast { expr, target_type } => Ok(CoreExpr::Cast {
                expr: Box::new(self.rewrite(expr, callables)?),
                target_type: target_type.clone(),
            }),
            CoreExpr::SqlQuery { parameters, .. } => {
                let mut query = expr.clone();
                let CoreExpr::SqlQuery {
                    parameters: lowered,
                    ..
                } = &mut query
                else {
                    unreachable!()
                };
                *lowered = self.rewrite_many(parameters, callables)?;
                Ok(query)
            }
            // Preserve the escaping lambda while normalizing statically known
            // calls in its body under parameter shadowing.
            CoreExpr::Lam {
                params,
                parameter_types,
                body,
            } => {
                let mut scope = callables.clone();
                for pattern in params {
                    remove_pattern_callables(pattern, &mut scope);
                }
                Ok(CoreExpr::Lam {
                    params: params.clone(),
                    parameter_types: parameter_types.clone(),
                    body: Box::new(self.rewrite(body, &scope)?),
                })
            }
            // Whole-result named references are closure-lowered after closed-world
            // application admission; immediate invocation was handled above.
            CoreExpr::RemoteFunRef { .. } => Ok(expr.clone()),
            // A direct argument or field initializer keeps its original
            // capture snapshot. Its receiving signature can then supply
            // missing parameter types before generic specialization.
            CoreExpr::Var(name) => match callables.get(name) {
                Some(callable) if self.early.is_some() => {
                    self.reserve_static_expansion()?;
                    retain_terminal_callable(callable.clone(), Vec::new())
                }
                Some(_) => Err(format!(
                    "error[native_ir.function_value_escape]: `{name}` escapes static native lowering"
                )),
                None => Ok(expr.clone()),
            },
            _ => Ok(expr.clone()),
        }
    }

    /// Rewrites a sequence of expressions without changing evaluation order.
    fn rewrite_many(
        &mut self,
        expressions: &[CoreExpr],
        callables: &HashMap<String, StaticCallable>,
    ) -> Result<Vec<CoreExpr>, String> {
        expressions
            .iter()
            .map(|expr| self.rewrite(expr, callables))
            .collect()
    }

    fn rewrite_map_fields(
        &mut self,
        fields: &[crate::terlan_typeck::CoreMapExprField],
        callables: &HashMap<String, StaticCallable>,
    ) -> Result<Vec<crate::terlan_typeck::CoreMapExprField>, String> {
        fields
            .iter()
            .map(|field| {
                let mut field = field.clone();
                field.value = self.rewrite(&field.value, callables)?;
                Ok(field)
            })
            .collect()
    }

    fn rewrite_record_fields(
        &mut self,
        fields: &[crate::terlan_typeck::CoreRecordExprField],
        callables: &HashMap<String, StaticCallable>,
    ) -> Result<Vec<crate::terlan_typeck::CoreRecordExprField>, String> {
        fields
            .iter()
            .map(|field| {
                let mut field = field.clone();
                field.value = self.rewrite(&field.value, callables)?;
                Ok(field)
            })
            .collect()
    }

    fn rewrite_case_clauses(
        &mut self,
        clauses: &[crate::terlan_typeck::CoreCaseClause],
        callables: &HashMap<String, StaticCallable>,
    ) -> Result<Vec<crate::terlan_typeck::CoreCaseClause>, String> {
        // A clause body may contain the entire remaining binding chain.
        // Rebuild it once, without recursively cloning each untouched suffix.
        let mut rewritten = Vec::with_capacity(clauses.len());
        for clause in clauses {
            let mut scope = callables.clone();
            remove_pattern_callables(&clause.pattern, &mut scope);
            let guard = clause
                .guard
                .as_ref()
                .map(|guard| self.rewrite(guard, &scope))
                .transpose()?;
            let body = self.rewrite(&clause.body, &scope)?;
            rewritten.push(crate::terlan_typeck::CoreCaseClause {
                binding_success: clause.binding_success,
                pattern: clause.pattern.clone(),
                guard,
                body,
            });
        }
        Ok(rewritten)
    }

    /// Rewrites sequential bindings and erases callable-only bindings.
    fn rewrite_let(
        &mut self,
        bindings: &[CoreLetBinding],
        body: &CoreExpr,
        callables: &HashMap<String, StaticCallable>,
    ) -> Result<CoreExpr, String> {
        let mut scope = callables.clone();
        let mut lowered = Vec::new();
        for (index, binding) in bindings.iter().enumerate() {
            let CorePattern::Var(name) = &binding.pattern else {
                let value = self.rewrite(&binding.value, &scope)?;
                remove_pattern_callables(&binding.pattern, &mut scope);
                lowered.push(CoreLetBinding {
                    pattern: binding.pattern.clone(),
                    value,
                });
                continue;
            };
            let eligible = self
                .early
                .as_ref()
                .is_none_or(|names| match &binding.value {
                    CoreExpr::Lam { .. } => {
                        names.contains(name) && preflight::simple_lambda(&binding.value)
                    }
                    CoreExpr::Var(alias) => scope.contains_key(alias),
                    _ => false,
                });
            let callable = if eligible {
                self.static_callable(&binding.value, &scope)?
            } else {
                None
            };
            if let Some(callable) = callable {
                let terminal_escape = index + 1 == bindings.len()
                    && matches!(body, CoreExpr::Var(body_name) if body_name == name);
                if terminal_escape {
                    return retain_terminal_callable(callable, lowered);
                }
                let callable = self.snapshot_captures(callable, &mut lowered)?;
                scope.insert(name.clone(), callable);
                continue;
            }
            let value = self.rewrite(&binding.value, &scope)?;
            scope.remove(name);
            lowered.push(CoreLetBinding {
                pattern: binding.pattern.clone(),
                value,
            });
        }
        let body = self.rewrite(body, &scope)?;
        if lowered.is_empty() {
            Ok(body)
        } else {
            Ok(CoreExpr::Let {
                bindings: lowered,
                body: Box::new(body),
            })
        }
    }

    /// Resolves and expands one function-value invocation.
    fn rewrite_function_call(
        &mut self,
        callable: StaticCallable,
        args: &[CoreExpr],
        callables: &HashMap<String, StaticCallable>,
    ) -> Result<CoreExpr, String> {
        self.reserve_static_expansion()?;
        let args = self.rewrite_many(args, callables)?;
        match callable {
            StaticCallable::Remote { function, arity } => {
                if arity != args.len() {
                    return Err(static_arity_error(arity, args.len()));
                }
                Ok(CoreExpr::Call {
                    type_args: Vec::new(),
                    function,
                    args,
                })
            }
            StaticCallable::Lambda {
                mut params,
                mut body,
                parameter_types,
            } => {
                if params.len() != args.len() {
                    return Err(static_arity_error(params.len(), args.len()));
                }
                // All arguments are evaluated in the caller's scope. A
                // preceding parameter must never shadow a later argument.
                if self.early.is_some() || params.len() > 1 {
                    let mut renames = HashMap::new();
                    for name in &mut params {
                        let prefix = if self.early.is_some() {
                            LOCAL_ARGUMENT
                        } else {
                            "$native_static_argument_"
                        };
                        let fresh = format!("{prefix}{}_{}", self.capture_ordinal, name);
                        self.capture_ordinal += 1;
                        renames.insert(std::mem::replace(name, fresh.clone()), fresh);
                    }
                    *body = rename_free_variables(&body, &renames, &mut HashSet::new());
                }
                let bindings = params
                    .into_iter()
                    .zip(args)
                    .enumerate()
                    .map(|(index, (name, value))| {
                        // An explicit parameter domain governs overload choice.
                        // Preserve the argument expression as the storage witness.
                        let value = match parameter_types.get(index) {
                            Some(Some(ty)) if self.early.is_some() => CoreExpr::Cast {
                                expr: Box::new(value),
                                target_type: ty.clone(),
                            },
                            _ => value,
                        };
                        CoreLetBinding {
                            pattern: CorePattern::Var(name),
                            value,
                        }
                    })
                    .collect();
                self.rewrite(&CoreExpr::Let { bindings, body }, callables)
            }
        }
    }

    /// Reserves one bounded static expansion before adding another recursive
    /// call frame.
    fn reserve_static_expansion(&mut self) -> Result<(), String> {
        self.expansions = self.expansions.saturating_add(1);
        if self.expansions > MAX_STATIC_CALL_EXPANSIONS {
            return Err(format!(
                "error[native_ir.specialization_limit]: static function-value expansion exceeds {MAX_STATIC_CALL_EXPANSIONS} calls"
            ));
        }
        self.budget.reserve(
            super::specialization_budget::SpecializationKind::StaticCallable,
            self.module,
            1,
        )?;
        Ok(())
    }

    /// Resolves one expression into a statically erasable callable.
    fn static_callable(
        &mut self,
        expr: &CoreExpr,
        callables: &HashMap<String, StaticCallable>,
    ) -> Result<Option<StaticCallable>, String> {
        match expr {
            CoreExpr::Var(name) => Ok(callables.get(name).cloned()),
            CoreExpr::RemoteFunRef {
                module,
                function,
                arity,
            } => Ok(Some(StaticCallable::Remote {
                function: format!("{module}.{function}"),
                arity: *arity,
            })),
            CoreExpr::Lam {
                params,
                parameter_types,
                body,
            } => {
                let params = params
                    .iter()
                    .map(|pattern| match pattern {
                        CorePattern::Var(name) => {
                            let coverage = super::lowering_coverage::pattern_coverage(pattern);
                            debug_assert!(!coverage.node.is_empty());
                            Ok(name.clone())
                        }
                        _ => Err(
                            "error[native_ir.closure_pattern]: static lambda parameters must be variable patterns"
                                .to_string(),
                        ),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut lexical_callables = callables.clone();
                for param in &params {
                    lexical_callables.remove(param);
                }
                Ok(Some(StaticCallable::Lambda {
                    params,
                    parameter_types: parameter_types.clone(),
                    body: Box::new(self.rewrite(body, &lexical_callables)?),
                }))
            }
            _ => Ok(None),
        }
    }

    /// Snapshots a lambda's lexical variables at closure creation time.
    fn snapshot_captures(
        &mut self,
        callable: StaticCallable,
        bindings: &mut Vec<CoreLetBinding>,
    ) -> Result<StaticCallable, String> {
        let StaticCallable::Lambda {
            params,
            parameter_types,
            body,
        } = callable
        else {
            return Ok(callable);
        };
        let parameter_names = params.iter().cloned().collect::<HashSet<_>>();
        let mut captures = free_variables(&body)
            .into_iter()
            .filter(|name| !parameter_names.contains(name))
            .collect::<Vec<_>>();
        captures.sort();
        if captures.len() > MAX_STATIC_CLOSURE_CAPTURES {
            return Err(format!(
                "error[native_ir.closure_capture_limit]: static closure captures {} values; maximum is {MAX_STATIC_CLOSURE_CAPTURES}",
                captures.len()
            ));
        }
        let mut renames = HashMap::new();
        for capture in captures {
            let prefix = if self.early.is_some() {
                "$native_local_capture"
            } else {
                "$native_closure_capture"
            };
            let fresh = format!("{prefix}_{}_{}", self.capture_ordinal, capture);
            self.capture_ordinal = self.capture_ordinal.saturating_add(1);
            bindings.push(CoreLetBinding {
                pattern: CorePattern::Var(fresh.clone()),
                value: CoreExpr::Var(capture.clone()),
            });
            renames.insert(capture, fresh);
        }
        Ok(StaticCallable::Lambda {
            parameter_types,
            params,
            body: Box::new(rename_free_variables(&body, &renames, &mut HashSet::new())),
        })
    }
}

fn remove_pattern_callables(
    pattern: &CorePattern,
    callables: &mut HashMap<String, StaticCallable>,
) {
    let mut names = HashSet::new();
    bind_static_pattern(pattern, &mut names);
    for name in names {
        callables.remove(&name);
    }
}

/// Reifies one terminal static binding for later owned-closure conversion.
///
/// Keeping this construction outside the recursive normalizer avoids placing a
/// full `CoreExpr` temporary in every static-expansion stack frame.
#[cold]
fn retain_terminal_callable(
    callable: StaticCallable,
    bindings: Vec<CoreLetBinding>,
) -> Result<CoreExpr, String> {
    let escaped = match callable {
        StaticCallable::Lambda {
            params,
            parameter_types,
            body,
        } => CoreExpr::Lam {
            parameter_types,
            params: params.into_iter().map(CorePattern::Var).collect(),
            body,
        },
        StaticCallable::Remote { function, arity } => {
            let (module, function) = function.rsplit_once('.').ok_or_else(|| {
                "error[native_ir.function_value_target]: terminal named function value is not qualified"
                    .to_string()
            })?;
            CoreExpr::RemoteFunRef {
                module: module.to_string(),
                function: function.to_string(),
                arity,
            }
        }
    };
    Ok(if bindings.is_empty() {
        escaped
    } else {
        CoreExpr::Let {
            bindings,
            body: Box::new(escaped),
        }
    })
}

/// Produces the stable static-call arity diagnostic.
fn static_arity_error(expected: usize, actual: usize) -> String {
    format!(
        "error[native_ir.function_value_arity]: expected {expected} arguments but received {actual}"
    )
}

#[cfg(test)]
#[path = "static_callable/expansion_test.rs"]
mod expansion_test;
