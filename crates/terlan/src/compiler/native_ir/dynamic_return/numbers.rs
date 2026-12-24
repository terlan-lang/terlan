//! Preserve scalar tags at Number boundaries that remain open after specialization.
//! Arithmetic stays in the normal scalar lowerer, including overflow and promotion.

use std::{collections::HashMap, sync::Arc};

use crate::terlan_typeck::{
    visit_core_expr_children_mut, CoreEffectSet, CoreExpr, CoreIfClause, CoreIntrinsicCall,
    CoreIntrinsicId, CoreLetBinding, CoreModule, CorePattern, CoreType,
};

use super::super::generic_specialization::replace_binding_type;
use super::super::{
    expression, structured_case, LocalFunctionIdentity, NativeFunctionCoreTypes, VariableTypes,
};

#[derive(Default)]
struct Signatures {
    results: NativeFunctionCoreTypes,
    inputs: HashMap<LocalFunctionIdentity, Vec<usize>>,
}

impl Signatures {
    fn insert(&mut self, name: String, function: &crate::terlan_typeck::CoreFunction) {
        let key = (name, function.arity);
        if let Some(result @ (CoreType::Number | CoreType::Int | CoreType::Float)) =
            &function.core_return_type
        {
            self.results.insert(key.clone(), Arc::new(result.clone()));
        }
        for (i, param) in function.params.iter().enumerate() {
            if param.core_ty == Some(CoreType::Number) {
                self.inputs.entry(key.clone()).or_default().push(i);
            }
        }
    }

    // Carry the actual result of each child upwards. Re-inferring from the
    // generated tag tests would repeatedly walk nested arithmetic expressions.
    fn rewrite(&self, value: &mut CoreExpr, vars: &VariableTypes) -> Option<CoreType> {
        match value {
            // Tuple matching may project the fields directly without ever
            // allocating the product. Give each field its checked storage
            // before that optimization can expose an unboxed number.
            CoreExpr::Cast {
                expr,
                target_type: CoreType::Tuple(fields),
            } if matches!(expr.as_ref(), CoreExpr::Tuple(items) if items.len() == fields.len()) => {
                self.rewrite_tuple(expr, fields, vars);
                Some(CoreType::Tuple(fields.clone()))
            }
            CoreExpr::Let { bindings, body } => {
                let mut scope = vars.clone();
                for binding in bindings {
                    let ty = self.rewrite(&mut binding.value, &scope);
                    replace_binding_type(&binding.pattern, ty.as_ref(), &mut scope);
                }
                self.rewrite(body, &scope)
            }
            CoreExpr::If { clauses } => {
                let mut join = Join::default();
                for clause in clauses.iter_mut() {
                    self.rewrite(&mut clause.condition, vars);
                    join.add(self.rewrite(&mut clause.body, vars));
                }
                join.finish(value)
            }
            CoreExpr::Case { scrutinee, clauses } => {
                let found = self.rewrite(scrutinee, vars);
                let mut join = Join::default();
                self.join_clauses(clauses, found, vars, &mut join);
                join.finish(value)
            }
            CoreExpr::Try {
                body,
                of_clauses,
                catch_clauses,
                after_clause,
            } => {
                let found = self.rewrite(body, vars);
                let mut join = Join::default();
                if of_clauses.is_empty() {
                    join.add(found);
                } else {
                    self.join_clauses(of_clauses, found, vars, &mut join);
                }
                // A catch pattern receives the failure status. Cleanup is
                // evaluated but never contributes to the selected result.
                self.join_clauses(
                    catch_clauses,
                    Some(CoreType::FAILURE_STATUS.clone()),
                    vars,
                    &mut join,
                );
                if let Some(after) = after_clause {
                    self.rewrite(&mut after.trigger, vars);
                    self.rewrite(&mut after.body, vars);
                }
                join.finish(value)
            }
            CoreExpr::Lam {
                params,
                parameter_types,
                body,
            } => {
                let mut scope = vars.clone();
                for (i, param) in params.iter().enumerate() {
                    replace_binding_type(
                        param,
                        parameter_types.get(i).and_then(Option::as_ref),
                        &mut scope,
                    );
                }
                self.rewrite(body, &scope);
                None
            }
            CoreExpr::Call { function, args, .. } => {
                let key = (function.clone(), args.len());
                let inputs = self.inputs.get(&key);
                for (i, arg) in args.iter_mut().enumerate() {
                    let ty = self.rewrite(arg, vars);
                    if inputs.is_some_and(|indices| indices.contains(&i))
                        && ty != Some(CoreType::Number)
                    {
                        pack(arg);
                    }
                }
                self.results.get(&key).map(|result| result.as_ref().clone())
            }
            CoreExpr::UnaryOp { operator, operand } if operator == "-" => {
                let ty = self.rewrite(operand, vars);
                if ty == Some(CoreType::Number) {
                    let binding = take_operand(LEFT, operand);
                    *value = CoreExpr::Let {
                        bindings: vec![binding],
                        body: Box::new(dispatch(LEFT, true, |operand| {
                            cast(
                                CoreExpr::UnaryOp {
                                    operator: "-".into(),
                                    operand: Box::new(operand),
                                },
                                CoreType::Number,
                            )
                        })),
                    };
                }
                ty
            }
            CoreExpr::BinaryOp {
                operator,
                left,
                right,
            } => {
                let a = self.rewrite(left, vars);
                let b = self.rewrite(right, vars);
                let dynamic_left = a == Some(CoreType::Number);
                let dynamic_right = b == Some(CoreType::Number);
                let result = expression::infer_core_binary_type(operator, a, b)?;
                if dynamic_left || dynamic_right {
                    // Evaluate both operands exactly once, in source order. The
                    // branches reference only locals, never the source expressions.
                    let bindings = vec![take_operand(LEFT, left), take_operand(RIGHT, right)];
                    let body = dispatch(LEFT, dynamic_left, |left| {
                        dispatch(RIGHT, dynamic_right, |right| {
                            let scalar = CoreExpr::BinaryOp {
                                operator: operator.clone(),
                                left: Box::new(left.clone()),
                                right: Box::new(right),
                            };
                            if result == CoreType::Number {
                                cast(scalar, CoreType::Number)
                            } else {
                                scalar
                            }
                        })
                    });
                    *value = CoreExpr::Let {
                        bindings,
                        body: Box::new(body),
                    };
                }
                Some(result)
            }
            _ => {
                visit_core_expr_children_mut(value, &mut |child| {
                    self.rewrite(child, vars);
                });
                match value {
                    CoreExpr::Int(_)
                    | CoreExpr::Float(_)
                    | CoreExpr::Tuple(_)
                    | CoreExpr::Var(_)
                    | CoreExpr::Cast { .. }
                    | CoreExpr::Intrinsic(_)
                    | CoreExpr::FieldAccess { .. }
                    | CoreExpr::RecordAccess { .. }
                    | CoreExpr::Index { .. }
                    | CoreExpr::FunctionCall { .. } => {
                        structured_case::core_expr_type(value, vars, &self.results)
                    }
                    _ => None,
                }
            }
        }
    }
    fn join_clauses(
        &self,
        clauses: &mut [crate::terlan_typeck::CoreCaseClause],
        scrutinee: Option<CoreType>,
        vars: &VariableTypes,
        join: &mut Join,
    ) {
        for clause in clauses {
            let mut scope = vars.clone();
            replace_binding_type(&clause.pattern, scrutinee.as_ref(), &mut scope);
            if let Some(guard) = &mut clause.guard {
                self.rewrite(guard, &scope);
            }
            join.add(self.rewrite(&mut clause.body, &scope));
        }
    }

    fn rewrite_tuple(
        &self,
        value: &mut CoreExpr,
        fields: &[crate::terlan_typeck::CoreTupleTypeElem],
        vars: &VariableTypes,
    ) {
        use crate::terlan_typeck::CoreTupleTypeElem;
        let CoreExpr::Tuple(items) = value else {
            return;
        };
        for (item, field) in items.iter_mut().zip(fields) {
            let (CoreTupleTypeElem::Type(expected) | CoreTupleTypeElem::Field { ty: expected, .. }) =
                field;
            if let (CoreType::Tuple(nested), CoreExpr::Tuple(children)) = (expected, &*item) {
                if nested.len() == children.len() {
                    self.rewrite_tuple(item, nested, vars);
                    continue;
                }
            }
            let actual = self.rewrite(item, vars);
            if *expected == CoreType::Number && actual != Some(CoreType::Number) {
                pack(item);
            }
        }
    }
}

/// A local numeric join need not appear in the function signature. Keep
/// homogeneous arms scalar, and never reinterpret an unrelated union.
#[derive(Default)]
struct Join {
    kind: Option<CoreType>,
    unknown: bool,
    mixed: bool,
}

impl Join {
    fn add(&mut self, ty: Option<CoreType>) {
        match ty {
            Some(ty @ (CoreType::Int | CoreType::Float | CoreType::Number)) => {
                if self.kind.as_ref().is_some_and(|prior| prior != &ty) {
                    self.mixed = true;
                }
                self.kind = Some(ty);
            }
            Some(CoreType::Never) => {}
            _ => self.unknown = true,
        }
    }

    fn finish(self, value: &mut CoreExpr) -> Option<CoreType> {
        if self.unknown {
            return None;
        }
        if self.mixed {
            pack(value);
            Some(CoreType::Number)
        } else {
            self.kind
        }
    }
}

/// Specialization and execution must agree about a mixed numeric result.
/// Do not infer this layout when any arm lacks type evidence.
pub(in crate::compiler::native_ir) fn mixed_number_result<'a>(
    types: impl IntoIterator<Item = &'a CoreType>,
) -> bool {
    let mut join = Join::default();
    for ty in types {
        match ty {
            CoreType::Int | CoreType::IntLiteral(_) => join.add(Some(CoreType::Int)),
            CoreType::Float | CoreType::Number | CoreType::Never => join.add(Some(ty.clone())),
            _ => return false,
        }
    }
    join.mixed
}

// These names cannot occur in source, and the operands are evaluated
// outside the nested operation's scope.
const LEFT: &str = "$number_left";
const RIGHT: &str = "$number_right";

fn take_operand(name: &str, operand: &mut CoreExpr) -> CoreLetBinding {
    CoreLetBinding {
        pattern: CorePattern::Var(name.into()),
        value: std::mem::replace(operand, CoreExpr::Int(0)),
    }
}

fn cast(expr: CoreExpr, target_type: CoreType) -> CoreExpr {
    CoreExpr::Cast {
        expr: Box::new(expr),
        target_type,
    }
}

fn dispatch(name: &str, tagged: bool, body: impl Fn(CoreExpr) -> CoreExpr) -> CoreExpr {
    let value = CoreExpr::Var(name.into());
    if !tagged {
        return body(value);
    }
    CoreExpr::If {
        clauses: vec![
            CoreIfClause {
                condition: CoreExpr::Intrinsic(CoreIntrinsicCall {
                    id: CoreIntrinsicId::ErasedValueIs(CoreType::Int),
                    args: vec![value.clone()],
                    return_type: CoreType::Bool,
                    effects: CoreEffectSet {
                        effects: vec!["pure".into()],
                    },
                    span: crate::terlan_syntax::span::Span::new(0, 0),
                }),
                body: body(cast(value.clone(), CoreType::Int)),
            },
            CoreIfClause {
                condition: CoreExpr::Atom("true".into()),
                body: body(cast(value, CoreType::Float)),
            },
        ],
    }
}

/// Place conversions on terminal values so control and suspension boundaries
/// remain visible to the continuation builder.
fn pack(value: &mut CoreExpr) {
    *value = super::super::case_lowering::contextualize_control_result(
        std::mem::replace(value, CoreExpr::Int(0)),
        &CoreType::Number,
    );
}

pub(in crate::compiler::native_ir) fn lower_numbers(cores: &mut [CoreModule]) {
    let mut signatures = Signatures::default();
    for module in cores.iter() {
        for f in &module.functions {
            signatures.insert(format!("{}.{}", module.module, f.name), f);
        }
    }
    for module in cores {
        for f in &module.functions {
            signatures.insert(f.name.clone(), f);
        }
        for f in &mut module.functions {
            let vars = f
                .params
                .iter()
                .filter_map(|p| Some((p.name.clone(), p.core_ty.clone()?)))
                .collect();
            for clause in &mut f.clauses {
                if let Some(guard) = clause.guard.as_mut().and_then(|g| g.core_expr.as_mut()) {
                    signatures.rewrite(guard, &vars);
                }
                if let Some(body) = clause.body.core_expr.as_mut() {
                    let ty = signatures.rewrite(body, &vars);
                    if f.core_return_type == Some(CoreType::Number) && ty != Some(CoreType::Number)
                    {
                        pack(body);
                    }
                }
            }
        }
        for f in &module.functions {
            let key = (f.name.clone(), f.arity);
            signatures.inputs.remove(&key);
            signatures.results.remove(&key);
        }
    }
}
