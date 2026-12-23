//! Scalar `Case` elimination before NativeIR admission.

use std::collections::HashSet;

mod binding_steps;
mod eager_operands;
mod function_heads;
mod limits;

use crate::terlan_typeck::{
    CoreCaseClause, CoreExpr, CoreFunction, CoreIfClause, CoreLetBinding, CoreModule, CorePattern,
    CoreType,
};

/// Maximum clauses admitted by one scalar case expression.
const MAX_SCALAR_CASE_CLAUSES: usize = 256;

/// Maximum nested scalar case expressions admitted in one body.
pub(super) const MAX_SCALAR_CASE_DEPTH: usize = 64;

/// Match predicate and lexical bindings produced from one scalar pattern.
struct ScalarPatternPlan {
    /// Predicate evaluated before the optional source guard.
    predicate: Option<CoreExpr>,
    /// Names bound to the complete scalar scrutinee for this clause.
    bindings: Vec<String>,
}

/// Stateful scalar-case normalizer with deterministic temporary identities.
struct ScalarCaseLowerer {
    /// Next compiler-generated scrutinee identity.
    scrutinee_ordinal: u64,
}

/// Eliminates supported scalar `Case` expressions from one CoreIR module.
///
/// Each scrutinee is evaluated exactly once into a compiler local. Ordered
/// clauses become existing `If` control flow, while pattern captures are
/// introduced independently around guards and selected bodies.
pub(super) fn lower_scalar_cases(core: &mut CoreModule) -> Result<(), String> {
    let mut lowerer = ScalarCaseLowerer {
        scrutinee_ordinal: 0,
    };
    for function in &mut core.functions {
        lowerer.normalize_function_head(function)?;
        for clause in &mut function.clauses {
            if let Some(body) = &mut clause.body.core_expr {
                limits::validate(body, MAX_SCALAR_CASE_CLAUSES, MAX_SCALAR_CASE_DEPTH)?;
                *body = lowerer.rewrite(body, 0)?;
            }
        }
    }
    Ok(())
}

/// Late passes can introduce control flow after the ordinary scalar pass.
/// Reuse its evaluation order, short-circuit and depth rules. Reserve the
/// upper half of the ordinal space so earlier temporaries cannot be captured.
pub(super) fn lower_generated_cases(expr: &mut CoreExpr) -> Result<(), String> {
    limits::validate(expr, MAX_SCALAR_CASE_CLAUSES, MAX_SCALAR_CASE_DEPTH)?;
    *expr = ScalarCaseLowerer {
        scrutinee_ordinal: 1 << 63,
    }
    .rewrite(expr, 0)?;
    Ok(())
}

impl ScalarCaseLowerer {
    /// Moves a single function clause's structural head patterns into its body.
    ///
    /// Native functions use ordinary named ABI parameters. Source-level head
    /// destructuring therefore becomes the same bounded `Case` representation
    /// used by expression and lambda patterns. Binary-layout heads also recover
    /// their concrete VM value type when the source annotation was a
    /// shape-expanded layout rather than ordinary type text.
    fn normalize_function_head(&mut self, function: &mut CoreFunction) -> Result<(), String> {
        if function.clauses.len() > 1
            || function.clauses.first().is_some_and(|clause| {
                clause.guard.is_some()
                    && clause.core_patterns.iter().zip(&function.params).all(|(pattern, parameter)| {
                        matches!(pattern, Some(CorePattern::Var(name)) if name == &parameter.name)
                    })
            })
        {
            return function_heads::normalize(function).map_err(String::from);
        }
        let [clause] = function.clauses.as_mut_slice() else {
            return Ok(());
        };
        if clause.core_patterns.len() != function.params.len() {
            return Ok(());
        }
        let has_structured_head = clause
            .core_patterns
            .iter()
            .zip(&function.params)
            .any(|(pattern, parameter)| {
                !matches!(pattern, Some(CorePattern::Var(name)) if name == &parameter.name)
            });
        if !has_structured_head {
            return Ok(());
        }

        let mut body = clause.body.core_expr.take().ok_or_else(|| {
            format!(
                "error[native_ir.function_head_body]: `{}/{}` has no typed CoreIR body",
                function.name, function.arity
            )
        })?;
        let mut source_guard = clause
            .guard
            .take()
            .map(|guard| {
                guard.core_expr.ok_or_else(|| {
                    format!(
                        "error[native_ir.function_head_guard]: `{}/{}` has no typed CoreIR guard",
                        function.name, function.arity
                    )
                })
            })
            .transpose()?;

        for (parameter, pattern) in function
            .params
            .iter_mut()
            .zip(clause.core_patterns.iter_mut())
            .rev()
        {
            let original = pattern.take().ok_or_else(|| {
                format!(
                    "error[native_ir.function_head_pattern]: `{}/{}` parameter `{}` has no typed CoreIR pattern",
                    function.name, function.arity, parameter.name
                )
            })?;
            if matches!(&original, CorePattern::BinaryLayout { .. }) {
                parameter.ty = "BitString".to_string();
                parameter.core_ty = Some(CoreType::Named("BitString".to_string()));
            }
            if matches!(&original, CorePattern::Var(name) if name == &parameter.name) {
                *pattern = Some(original);
                continue;
            }
            body = CoreExpr::Case {
                scrutinee: Box::new(CoreExpr::Var(parameter.name.clone())),
                clauses: vec![CoreCaseClause {
                    binding_success: false,
                    pattern: original,
                    guard: source_guard.take(),
                    body,
                }],
            };
            *pattern = Some(CorePattern::Var(parameter.name.clone()));
        }
        if source_guard.is_some() {
            return Err(format!(
                "error[native_ir.function_head_guard_scope]: `{}/{}` guard has no structural head pattern owner",
                function.name, function.arity
            ));
        }
        clause.body.core_expr = Some(body);
        Ok(())
    }

    /// Rewrites one expression and every executable child expression.
    fn rewrite(&mut self, expr: &CoreExpr, case_depth: usize) -> Result<CoreExpr, String> {
        // A tuple that escaped scalar replacement (e.g. a function
        // parameter) still has a positional contract. Reuse the ordinary
        // tuple destructurer, including its single evaluation of the base.
        if let CoreExpr::Index { base, index } = expr {
            if let Some((_, tuple @ CoreType::Tuple(fields))) = super::collections::tuple_base(base)
            {
                if let Some(slot) = super::collections::tuple_slot(tuple, index) {
                    let name = self.scalar_temporary();
                    let mut patterns = vec![CorePattern::Wildcard; fields.len()];
                    patterns[slot] = CorePattern::Var(name.clone());
                    let projection = CoreExpr::Case {
                        scrutinee: base.clone(),
                        clauses: vec![CoreCaseClause {
                            pattern: CorePattern::Tuple(patterns),
                            guard: None,
                            binding_success: false,
                            body: CoreExpr::Var(name),
                        }],
                    };
                    return self.rewrite(&projection, case_depth);
                }
            }
        }
        if let CoreExpr::Let { bindings, body } = expr {
            if bindings
                .iter()
                .any(|binding| !matches!(binding.pattern, CorePattern::Var(_)))
            {
                let normalized = self.normalize_let_bindings(bindings, body, case_depth)?;
                return self.rewrite(&normalized, case_depth);
            }
        }
        if let CoreExpr::Lam {
            params,
            parameter_types,
            body,
        } = expr
        {
            if params
                .iter()
                .any(|pattern| !matches!(pattern, CorePattern::Var(_)))
            {
                let mut lowered_body = body.as_ref().clone();
                let mut lowered_params = Vec::with_capacity(params.len());
                for pattern in params.iter().rev() {
                    let ordinal = self.scrutinee_ordinal;
                    self.scrutinee_ordinal = self.scrutinee_ordinal.saturating_add(1);
                    let parameter = format!("$native_lambda_{ordinal}_parameter");
                    lowered_body = CoreExpr::Case {
                        scrutinee: Box::new(CoreExpr::Var(parameter.clone())),
                        clauses: vec![CoreCaseClause {
                            binding_success: false,
                            pattern: pattern.clone(),
                            guard: None,
                            body: lowered_body,
                        }],
                    };
                    lowered_params.push(CorePattern::Var(parameter));
                }
                lowered_params.reverse();
                let mut lowered = CoreExpr::Lam {
                    parameter_types: parameter_types.clone(),
                    params: lowered_params,
                    body: Box::new(lowered_body),
                };
                self.rewrite_children(&mut lowered, case_depth)?;
                return Ok(lowered);
            }
        }
        if let CoreExpr::Case { scrutinee, clauses } = expr {
            if binding_steps::step(expr).is_some() {
                return self.rewrite_binding_steps(expr, case_depth);
            }
            if clauses.iter().all(|clause| scalar_pattern(&clause.pattern)) {
                return self.lower_case(scrutinee, clauses, case_depth);
            }
            let mut retained = expr.clone();
            self.rewrite_children(&mut retained, case_depth)?;
            return Ok(retained);
        }
        if let CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } = expr
        {
            let left = self.rewrite(left, case_depth)?;
            let right = self.rewrite(right, case_depth)?;
            if needs_control_binding(&left) || needs_control_binding(&right) {
                if operator == "and" {
                    return Ok(CoreExpr::If {
                        clauses: vec![
                            CoreIfClause {
                                condition: left,
                                body: right,
                            },
                            CoreIfClause {
                                condition: CoreExpr::Atom("true".to_string()),
                                body: CoreExpr::Atom("false".to_string()),
                            },
                        ],
                    });
                }
                if operator == "or" {
                    return Ok(CoreExpr::If {
                        clauses: vec![
                            CoreIfClause {
                                condition: left,
                                body: CoreExpr::Atom("true".to_string()),
                            },
                            CoreIfClause {
                                condition: CoreExpr::Atom("true".to_string()),
                                body: right,
                            },
                        ],
                    });
                }
                return Ok(self.bind_eager_operands(CoreExpr::BinaryOp {
                    operator: operator.clone(),
                    left: Box::new(left),
                    right: Box::new(right),
                }));
            }
            return Ok(CoreExpr::BinaryOp {
                operator: operator.clone(),
                left: Box::new(left),
                right: Box::new(right),
            });
        }

        let mut lowered = expr.clone();
        self.rewrite_children(&mut lowered, case_depth)?;
        Ok(self.bind_eager_operands(lowered))
    }

    /// Rewrites ordered destructuring bindings into single-evaluation cases.
    fn normalize_let_bindings(
        &mut self,
        bindings: &[CoreLetBinding],
        body: &CoreExpr,
        case_depth: usize,
    ) -> Result<CoreExpr, String> {
        let Some((binding, remaining)) = bindings.split_first() else {
            return self.rewrite(body, case_depth);
        };
        let value = self.rewrite(&binding.value, case_depth)?;
        let continuation = self.normalize_let_bindings(remaining, body, case_depth)?;
        if matches!(&binding.pattern, CorePattern::Var(_)) {
            return Ok(CoreExpr::Let {
                bindings: vec![CoreLetBinding {
                    pattern: binding.pattern.clone(),
                    value,
                }],
                body: Box::new(continuation),
            });
        }

        let ordinal = self.scrutinee_ordinal;
        self.scrutinee_ordinal = self.scrutinee_ordinal.saturating_add(1);
        let temporary = format!("$native_let_{ordinal}_scrutinee");
        // A wildcard still evaluates its value exactly once, but introduces
        // no pattern decision or scrutinee capture across later suspensions.
        if matches!(binding.pattern, CorePattern::Wildcard) {
            return Ok(CoreExpr::Let {
                bindings: vec![CoreLetBinding {
                    pattern: CorePattern::Var(temporary),
                    value,
                }],
                body: Box::new(continuation),
            });
        }
        Ok(CoreExpr::Let {
            bindings: vec![CoreLetBinding {
                pattern: CorePattern::Var(temporary.clone()),
                value,
            }],
            body: Box::new(CoreExpr::Case {
                scrutinee: Box::new(CoreExpr::Var(temporary)),
                clauses: vec![CoreCaseClause {
                    binding_success: false,
                    pattern: binding.pattern.clone(),
                    guard: None,
                    body: continuation,
                }],
            }),
        })
    }

    /// Rewrites all child expressions while preserving the parent node.
    fn rewrite_children(&mut self, expr: &mut CoreExpr, case_depth: usize) -> Result<(), String> {
        match expr {
            CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
                self.rewrite_many(items, case_depth)?;
            }
            CoreExpr::ListCons { head, tail } => {
                **head = self.rewrite(head, case_depth)?;
                **tail = self.rewrite(tail, case_depth)?;
            }
            CoreExpr::Index { base, index } => {
                **base = self.rewrite(base, case_depth)?;
                **index = self.rewrite(index, case_depth)?;
            }
            CoreExpr::ListComprehension {
                expr,
                generators,
                guards,
                ..
            } => {
                **expr = self.rewrite(expr, case_depth)?;
                for generator in generators {
                    generator.source = self.rewrite(&generator.source, case_depth)?;
                }
                self.rewrite_many(guards, case_depth)?;
            }
            // A case initializer joins at the binding. Moving its lexical
            // suffix into every arm duplicates all remaining effects and
            // grows exponentially for a sequence of independent cases.
            // Suspending bindings already have a shared join continuation.
            CoreExpr::Let { bindings, body } => {
                for binding in bindings {
                    binding.value = self.rewrite(&binding.value, case_depth)?;
                }
                **body = self.rewrite(body, case_depth)?;
            }
            CoreExpr::Map(fields) => {
                for field in fields {
                    field.value = self.rewrite(&field.value, case_depth)?;
                }
            }
            CoreExpr::RecordConstruct { fields, .. }
            | CoreExpr::TemplateInstantiate { fields, .. } => {
                for field in fields {
                    field.value = self.rewrite(&field.value, case_depth)?;
                }
            }
            CoreExpr::FieldAccess { base, .. } | CoreExpr::RecordAccess { base, .. } => {
                **base = self.rewrite(base, case_depth)?;
            }
            CoreExpr::RecordUpdate { base, fields, .. } => {
                **base = self.rewrite(base, case_depth)?;
                for field in fields {
                    field.value = self.rewrite(&field.value, case_depth)?;
                }
            }
            CoreExpr::ConstructorChain { args, record, .. } => {
                self.rewrite_many(args, case_depth)?;
                **record = self.rewrite(record, case_depth)?;
            }
            CoreExpr::RemoteCall { args, .. }
            | CoreExpr::ConstructorCall { args, .. }
            | CoreExpr::Call { args, .. } => self.rewrite_many(args, case_depth)?,
            CoreExpr::MutableReceiverCall { receiver, args, .. } => {
                **receiver = self.rewrite(receiver, case_depth)?;
                self.rewrite_many(args, case_depth)?;
            }
            CoreExpr::FunctionCall { callee, args } => {
                **callee = self.rewrite(callee, case_depth)?;
                self.rewrite_many(args, case_depth)?;
            }
            CoreExpr::Cast { expr, .. } => **expr = self.rewrite(expr, case_depth)?,
            CoreExpr::Intrinsic(call) => self.rewrite_many(&mut call.args, case_depth)?,
            CoreExpr::SqlQuery { parameters, .. } => {
                self.rewrite_many(parameters, case_depth)?;
            }
            CoreExpr::Try {
                body,
                of_clauses,
                catch_clauses,
                after_clause,
            } => {
                **body = self.rewrite(body, case_depth)?;
                self.rewrite_case_clauses(of_clauses, case_depth)?;
                self.rewrite_case_clauses(catch_clauses, case_depth)?;
                if let Some(after) = after_clause {
                    *after.trigger = self.rewrite(&after.trigger, case_depth)?;
                    *after.body = self.rewrite(&after.body, case_depth)?;
                }
            }
            CoreExpr::If { clauses } => {
                for clause in clauses {
                    clause.condition = self.rewrite(&clause.condition, case_depth)?;
                    clause.body = self.rewrite(&clause.body, case_depth)?;
                }
            }
            CoreExpr::Lam { body, .. } => **body = self.rewrite(body, case_depth)?,
            CoreExpr::UnaryOp { operand, .. } => {
                **operand = self.rewrite(operand, case_depth)?;
            }
            CoreExpr::BinaryOp { left, right, .. } => {
                **left = self.rewrite(left, case_depth)?;
                **right = self.rewrite(right, case_depth)?;
            }
            CoreExpr::Case { scrutinee, clauses } => {
                **scrutinee = self.rewrite(scrutinee, case_depth + 1)?;
                self.rewrite_case_clauses(clauses, case_depth + 1)?;
            }
            CoreExpr::Int(_)
            | CoreExpr::Float(_)
            | CoreExpr::Binary(_)
            | CoreExpr::Atom(_)
            | CoreExpr::Var(_)
            | CoreExpr::RemoteFunRef { .. } => {}
        }
        Ok(())
    }

    /// Rewrites a mutable ordered expression sequence in place.
    fn rewrite_many(
        &mut self,
        expressions: &mut [CoreExpr],
        case_depth: usize,
    ) -> Result<(), String> {
        for expression in expressions {
            *expression = self.rewrite(expression, case_depth)?;
        }
        Ok(())
    }

    /// Rewrites nested expressions retained by a non-`Case` clause owner.
    fn rewrite_case_clauses(
        &mut self,
        clauses: &mut [CoreCaseClause],
        case_depth: usize,
    ) -> Result<(), String> {
        for clause in clauses {
            if let Some(guard) = &mut clause.guard {
                *guard = self.rewrite(guard, case_depth)?;
            }
            clause.body = self.rewrite(&clause.body, case_depth)?;
        }
        Ok(())
    }

    /// Lowers one scalar case into a single-evaluation `Let` and ordered `If`.
    fn lower_case(
        &mut self,
        scrutinee: &CoreExpr,
        clauses: &[CoreCaseClause],
        case_depth: usize,
    ) -> Result<CoreExpr, String> {
        if clauses.is_empty() {
            return Err("error[native_ir.case_empty]: scalar case has no clauses".to_string());
        }
        if clauses.len() > MAX_SCALAR_CASE_CLAUSES {
            return Err(format!(
                "error[native_ir.case_clause_limit]: scalar case has {} clauses; maximum is {MAX_SCALAR_CASE_CLAUSES}",
                clauses.len()
            ));
        }
        if case_depth >= MAX_SCALAR_CASE_DEPTH {
            return Err(format!(
                "error[native_ir.case_depth_limit]: scalar case nesting exceeds {MAX_SCALAR_CASE_DEPTH} expressions"
            ));
        }

        let temporary = self.scalar_temporary();
        let scrutinee = self.rewrite(scrutinee, case_depth + 1)?;
        let mut rewritten = Vec::with_capacity(clauses.len());
        for clause in clauses {
            rewritten.push(self.rewrite_clause(clause, case_depth + 1)?);
        }
        Self::assemble_scalar_case(temporary, scrutinee, rewritten)
    }

    fn scalar_temporary(&mut self) -> String {
        let ordinal = self.scrutinee_ordinal;
        self.scrutinee_ordinal = self.scrutinee_ordinal.saturating_add(1);
        format!("$native_case_{ordinal}_scrutinee")
    }

    fn rewrite_clause(
        &mut self,
        clause: &CoreCaseClause,
        depth: usize,
    ) -> Result<CoreCaseClause, String> {
        Ok(CoreCaseClause {
            binding_success: clause.binding_success,
            pattern: clause.pattern.clone(),
            guard: clause
                .guard
                .as_ref()
                .map(|guard| self.rewrite(guard, depth))
                .transpose()?,
            body: self.rewrite(&clause.body, depth)?,
        })
    }

    /// Operands and continuations have already been rewritten exactly once.
    fn assemble_scalar_case(
        temporary: String,
        scrutinee: CoreExpr,
        clauses: Vec<CoreCaseClause>,
    ) -> Result<CoreExpr, String> {
        let mut lowered_clauses = Vec::with_capacity(clauses.len());
        for clause in clauses {
            let plan = scalar_pattern_plan(&clause.pattern, &temporary)?;
            let guard = clause
                .guard
                .unwrap_or_else(|| CoreExpr::Atom("true".to_string()));
            let guarded = bind_pattern_names(&plan.bindings, &temporary, guard);
            // Clause order is not coverage evidence. A final literal still
            // needs its predicate; only an irrefutable pattern has none.
            let condition = match plan.predicate {
                Some(predicate) => CoreExpr::BinaryOp {
                    operator: "and".to_string(),
                    left: Box::new(predicate),
                    right: Box::new(guarded),
                },
                None => guarded,
            };
            lowered_clauses.push(CoreIfClause {
                condition,
                body: bind_pattern_names(&plan.bindings, &temporary, clause.body),
            });
        }

        Ok(CoreExpr::Let {
            bindings: vec![CoreLetBinding {
                pattern: CorePattern::Var(temporary),
                value: scrutinee,
            }],
            body: Box::new(CoreExpr::If {
                clauses: lowered_clauses,
            }),
        })
    }
}

/// Pushes a checked result type to terminal control values.
///
/// Keeping `If`, `Case`, and `Let` as the outer node lets suspension-region
/// discovery see calls inside their selected branches. It also preserves
/// effectful prefixes such as diagnostic logging before a nullary `None`
/// result instead of replacing the entire wrapper during typed allocation.
pub(in crate::compiler::native_ir) fn contextualize_control_result(
    expr: CoreExpr,
    target_type: &CoreType,
) -> CoreExpr {
    fn result_clauses(
        clauses: Vec<crate::terlan_typeck::CoreCaseClause>,
        target: &CoreType,
    ) -> Vec<crate::terlan_typeck::CoreCaseClause> {
        clauses
            .into_iter()
            .map(|mut clause| {
                clause.body = contextualize_control_result(clause.body, target);
                clause
            })
            .collect()
    }
    match expr {
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } if *target_type == CoreType::Bool && matches!(operator.as_str(), "and" | "or") => {
            // Short-circuit expressions already produce Bool. A cast would hide
            // their control boundary from admission and suspension composition.
            CoreExpr::BinaryOp {
                operator,
                left,
                right,
            }
        }
        CoreExpr::Cast {
            expr,
            target_type: CoreType::Bool,
        } if *target_type == CoreType::Bool
            && matches!(expr.as_ref(), CoreExpr::BinaryOp { operator, .. } if matches!(operator.as_str(), "and" | "or")) =>
        {
            *expr
        }
        CoreExpr::If { clauses } => CoreExpr::If {
            clauses: clauses
                .into_iter()
                .map(|clause| crate::terlan_typeck::CoreIfClause {
                    condition: clause.condition,
                    body: contextualize_control_result(clause.body, target_type),
                })
                .collect(),
        },
        CoreExpr::Case { scrutinee, clauses } => CoreExpr::Case {
            scrutinee,
            clauses: result_clauses(clauses, target_type),
        },
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            // With explicit success patterns the protected body is their
            // scrutinee. Only the selected result crosses the boundary.
            let body = if of_clauses.is_empty() {
                Box::new(contextualize_control_result(*body, target_type))
            } else {
                body
            };
            CoreExpr::Try {
                body,
                of_clauses: result_clauses(of_clauses, target_type),
                catch_clauses: result_clauses(catch_clauses, target_type),
                after_clause,
            }
        }
        CoreExpr::Let { bindings, body } => CoreExpr::Let {
            bindings,
            body: Box::new(contextualize_control_result(*body, target_type)),
        },
        CoreExpr::Cast {
            expr,
            target_type: existing,
        } if (existing == *target_type
            || super::structured_case::control_types_equivalent(&existing, target_type))
            && matches!(
                expr.as_ref(),
                CoreExpr::If { .. }
                    | CoreExpr::Case { .. }
                    | CoreExpr::Let { .. }
                    | CoreExpr::Try { .. }
            ) =>
        {
            // A checked contextual cast must not obscure the control node.
            // Suspension lowering discovers and composes calls in individual
            // branches only while If/Case/Let remains the outer expression.
            contextualize_control_result(*expr, target_type)
        }
        CoreExpr::Cast {
            expr,
            target_type: existing,
        } if existing == *target_type
            || super::structured_case::control_types_equivalent(&existing, target_type) =>
        {
            CoreExpr::Cast {
                expr,
                target_type: target_type.clone(),
            }
        }
        other => CoreExpr::Cast {
            expr: Box::new(other),
            target_type: target_type.clone(),
        },
    }
}

// Standalone Unit and a Unit inside a sum have different representations.
// Leave these patterns to the case planner until the subject type is known.
pub(super) fn unit_pattern(pattern: &CorePattern) -> bool {
    match pattern {
        CorePattern::Var(name) => name == "Unit",
        CorePattern::Atom(name) => matches!(name.as_str(), "Unit" | "unit"),
        CorePattern::Constructor { name, args, .. } => name == "Unit" && args.is_empty(),
        _ => false,
    }
}

fn scalar_pattern(pattern: &CorePattern) -> bool {
    match pattern {
        CorePattern::Wildcard
        | CorePattern::Var(_)
        | CorePattern::Int(_)
        | CorePattern::Float(_)
        | CorePattern::String(_)
        | CorePattern::Atom(_) => !unit_pattern(pattern),
        CorePattern::Alias { pattern, .. } => scalar_pattern(pattern),
        _ => false,
    }
}

/// Retained cases and conditionals containing VM transitions need their own
/// join before an eager consumer can use the result. Bind the conditional
/// as a whole so only the selected branch can perform its effects.
fn needs_control_binding(expr: &CoreExpr) -> bool {
    match expr {
        CoreExpr::Case { .. } => true,
        CoreExpr::Let { bindings, body } => {
            bindings
                .iter()
                .any(|binding| needs_control_binding(&binding.value))
                || needs_control_binding(body)
        }
        CoreExpr::If { clauses } => {
            super::contains_process_yield(expr)
                || clauses.iter().any(|clause| {
                    needs_control_binding(&clause.condition) || needs_control_binding(&clause.body)
                })
        }
        CoreExpr::BinaryOp { left, right, .. } => {
            needs_control_binding(left) || needs_control_binding(right)
        }
        _ => false,
    }
}

/// Source spellings that denote literals even in variable-shaped patterns.
/// The atom payload `unit` represents `Unit` only in an explicit atom node.
pub(super) fn is_literal_pattern_name(name: &str) -> bool {
    matches!(name, "true" | "false" | "Unit")
}

/// Produces matching and binding operations for the scalar pattern subset.
fn scalar_pattern_plan(
    pattern: &CorePattern,
    temporary: &str,
) -> Result<ScalarPatternPlan, String> {
    match pattern {
        CorePattern::Wildcard => Ok(ScalarPatternPlan {
            predicate: None,
            bindings: Vec::new(),
        }),
        CorePattern::Var(value) if is_literal_pattern_name(value) => Ok(ScalarPatternPlan {
            predicate: Some(scalar_equality(temporary, CoreExpr::Var(value.clone()))),
            bindings: Vec::new(),
        }),
        CorePattern::Var(name) => Ok(ScalarPatternPlan {
            predicate: None,
            bindings: vec![name.clone()],
        }),
        CorePattern::Int(value) => Ok(ScalarPatternPlan {
            predicate: Some(scalar_equality(temporary, CoreExpr::Int(*value))),
            bindings: Vec::new(),
        }),
        CorePattern::Float(value) => {
            let parsed = value.parse::<f64>().map_err(|error| {
                format!("error[native_ir.case_float]: invalid Float pattern `{value}`: {error}")
            })?;
            if !parsed.is_finite() {
                return Err(format!(
                    "error[native_ir.case_float]: invalid Float pattern `{value}`: value must be finite"
                ));
            }
            Ok(ScalarPatternPlan {
                predicate: Some(scalar_equality(temporary, CoreExpr::Float(value.clone()))),
                bindings: Vec::new(),
            })
        }
        CorePattern::String(value) => Ok(ScalarPatternPlan {
            predicate: Some(scalar_equality(
                temporary,
                CoreExpr::Binary(
                    serde_json::to_string(value)
                        .map_err(|error| format!("error[native_ir.case_string]: {error}"))?,
                ),
            )),
            bindings: Vec::new(),
        }),
        CorePattern::Atom(value) => Ok(ScalarPatternPlan {
            predicate: Some(scalar_equality(temporary, CoreExpr::Atom(value.clone()))),
            bindings: Vec::new(),
        }),
        CorePattern::Alias { alias, pattern } => {
            let mut plan = scalar_pattern_plan(pattern, temporary)?;
            plan.bindings.insert(0, alias.clone());
            let mut unique = HashSet::new();
            plan.bindings.retain(|name| unique.insert(name.clone()));
            Ok(plan)
        }
        unsupported => Err(format!(
            "error[native_ir.case_pattern]: `{}` is not in the scalar case pattern profile",
            pattern_name(unsupported)
        )),
    }
}

/// Creates one word-equality predicate against the case scrutinee local.
fn scalar_equality(temporary: &str, literal: CoreExpr) -> CoreExpr {
    CoreExpr::BinaryOp {
        operator: "==".to_string(),
        left: Box::new(CoreExpr::Var(temporary.to_string())),
        right: Box::new(literal),
    }
}

/// Wraps an expression in ordered scalar pattern bindings.
fn bind_pattern_names(names: &[String], temporary: &str, body: CoreExpr) -> CoreExpr {
    if names.is_empty() {
        return body;
    }
    CoreExpr::Let {
        bindings: names
            .iter()
            .map(|name| CoreLetBinding {
                pattern: CorePattern::Var(name.clone()),
                value: CoreExpr::Var(temporary.to_string()),
            })
            .collect(),
        body: Box::new(body),
    }
}

/// Returns a stable diagnostic name for one unsupported pattern family.
fn pattern_name(pattern: &CorePattern) -> &'static str {
    match pattern {
        CorePattern::Wildcard => "Wildcard",
        CorePattern::Var(_) => "Var",
        CorePattern::Int(_) => "Int",
        CorePattern::Float(_) => "Float",
        CorePattern::String(_) => "String",
        CorePattern::StringPattern(_) => "StringPattern",
        CorePattern::Atom(_) => "Atom",
        CorePattern::Tuple(_) => "Tuple",
        CorePattern::Alias { .. } => "Alias",
        CorePattern::List(_) => "List",
        CorePattern::ListCons { .. } => "ListCons",
        CorePattern::Map(_) => "Map",
        CorePattern::Record { .. } => "Record",
        CorePattern::BinaryLayout { .. } => "BinaryLayout",
        CorePattern::Constructor { .. } => "Constructor",
    }
}
