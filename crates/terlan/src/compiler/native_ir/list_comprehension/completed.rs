//! Compile-time normalization for completed Effect and GuardResult values.

use std::collections::HashMap;

use crate::terlan_typeck::{
    visit_core_expr_children_mut, CoreCaseClause, CoreExpr, CoreIntrinsicId, CoreLetBinding,
    CorePattern, CorePrimitiveIntrinsic, CoreTupleTypeElem, CoreType,
};

use super::super::{standard_abi::list_element, NativeIrResult};

const EFFECT_CONTAINER: &str = "std.core.Effect.Effect";
const EFFECT_SUCCEED: &str = "std.core.Effect.succeed";

/// Eliminates scheduler crossings for values proven to be completed effects.
pub(super) fn fold_completed_effect_runs(expr: &mut CoreExpr) {
    CompletedEffects::default().fold(expr);
}

/// Track reads by binding identity so escaping plans keep their wrapper, even
/// when a nested pattern temporarily shadows a plan with the same spelling.
#[derive(Default)]
struct CompletedEffects {
    active: HashMap<String, usize>,
    changes: Vec<(String, Option<usize>)>,
    plans: Vec<Plan>,
}

struct Plan {
    alias: String,
    binding: usize,
    retained: bool,
}

impl CompletedEffects {
    fn hide(&mut self, pattern: &CorePattern) {
        if !self.active.is_empty() {
            pattern.visit_bindings(|name, _| {
                if let Some((key, id)) = self.active.remove_entry(name) {
                    self.changes.push((key, Some(id)));
                }
            });
        }
    }

    fn restore(&mut self, mark: usize) {
        for (name, previous) in self.changes.drain(mark..).rev() {
            if let Some(id) = previous {
                self.active.insert(name, id);
            } else {
                self.active.remove(&name);
            }
        }
    }

    fn clauses(&mut self, clauses: &mut [CoreCaseClause]) {
        for clause in clauses {
            let mark = self.changes.len();
            self.hide(&clause.pattern);
            if let Some(guard) = &mut clause.guard {
                self.fold(guard);
            }
            self.fold(&mut clause.body);
            self.restore(mark);
        }
    }

    fn bindings(&mut self, bindings: &mut Vec<CoreLetBinding>, body: &mut CoreExpr) {
        let mark = self.changes.len();
        let first = self.plans.len();
        let mut rebuilt = Vec::with_capacity(bindings.len());
        for mut binding in std::mem::take(bindings) {
            // The initializer still sees the preceding binding of this name.
            self.fold(&mut binding.value);
            if let (CorePattern::Var(name), Some(payload)) =
                (&binding.pattern, completed_payload(&mut binding.value))
            {
                let id = self.plans.len();
                let alias = format!("$completed_effect_{id}_{name}");
                // Evaluate the payload once, including when its plan also escapes.
                rebuilt.push(CoreLetBinding {
                    pattern: CorePattern::Var(alias.clone()),
                    value: std::mem::replace(payload, CoreExpr::Var(alias.clone())),
                });
                self.plans.push(Plan {
                    alias,
                    binding: rebuilt.len(),
                    retained: false,
                });
                let previous = self.active.insert(name.clone(), id);
                self.changes.push((name.clone(), previous));
            } else {
                self.hide(&binding.pattern);
            }
            rebuilt.push(binding);
        }
        self.fold(body);
        self.restore(mark);
        for plan in self.plans.drain(first..) {
            if !plan.retained {
                rebuilt[plan.binding].value = CoreExpr::Atom("Unit".into());
            }
        }
        *bindings = rebuilt;
    }

    fn fold(&mut self, expr: &mut CoreExpr) {
        if let Some(argument) = run_argument(expr) {
            if let CoreExpr::Var(name) = argument {
                if let Some(&id) = self.active.get(name) {
                    *expr = CoreExpr::Var(self.plans[id].alias.clone());
                }
            } else {
                self.fold(argument);
                if let Some(payload) = completed_payload(argument) {
                    *expr = std::mem::replace(payload, CoreExpr::Atom(String::new()));
                }
            }
            return;
        }
        match expr {
            CoreExpr::Var(name) => {
                if let Some(&id) = self.active.get(name) {
                    self.plans[id].retained = true;
                }
            }
            CoreExpr::Let { bindings, body } => self.bindings(bindings, body),
            CoreExpr::Lam { params, body, .. } => {
                let mark = self.changes.len();
                for param in params {
                    self.hide(param);
                }
                self.fold(body);
                self.restore(mark);
            }
            CoreExpr::Case { scrutinee, clauses } => {
                self.fold(scrutinee);
                self.clauses(clauses);
            }
            CoreExpr::Try {
                body,
                of_clauses,
                catch_clauses,
                after_clause,
            } => {
                self.fold(body);
                self.clauses(of_clauses);
                self.clauses(catch_clauses);
                if let Some(after) = after_clause {
                    self.fold(&mut after.trigger);
                    self.fold(&mut after.body);
                }
            }
            CoreExpr::ListComprehension {
                expr,
                generators,
                guards,
                ..
            } => {
                let mark = self.changes.len();
                for generator in generators {
                    self.fold(&mut generator.source);
                    self.hide(&generator.pattern);
                }
                for guard in guards {
                    self.fold(guard);
                }
                self.fold(expr);
                self.restore(mark);
            }
            _ => visit_core_expr_children_mut(expr, &mut |child| self.fold(child)),
        }
    }
}

fn run_argument(expr: &mut CoreExpr) -> Option<&mut CoreExpr> {
    let args = match expr {
        CoreExpr::Intrinsic(call)
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmEffectRun)
            ) =>
        {
            &mut call.args
        }
        CoreExpr::Call { function, args, .. } if function == "std.core.Effect.run" => args,
        CoreExpr::RemoteCall {
            module,
            function,
            args,
            ..
        } if module == "std.core.Effect" && function == "run" => args,
        _ => return None,
    };
    let [arg] = args.as_mut_slice() else {
        return None;
    };
    Some(arg)
}

/// Only the checked standard constructor can introduce a completed plan.
pub(super) fn is_constructor(expr: &CoreExpr) -> bool {
    match expr {
        CoreExpr::Call { function, args, .. } => function == EFFECT_SUCCEED && args.len() == 1,
        CoreExpr::RemoteCall {
            module,
            function,
            args,
            ..
        } => module == "std.core.Effect" && function == "succeed" && args.len() == 1,
        _ => false,
    }
}

fn completed_payload(mut expr: &mut CoreExpr) -> Option<&mut CoreExpr> {
    while let CoreExpr::Cast { expr: inner, .. } = expr {
        expr = inner;
    }
    if !is_constructor(expr) {
        return None;
    }
    match expr {
        CoreExpr::Call { args, .. } | CoreExpr::RemoteCall { args, .. } => args.first_mut(),
        _ => None,
    }
}

/// Erases the zero-work `GuardResult.Completed` wrapper before a native branch.
pub(crate) fn lower_completed_guard_results(guards: &mut [CoreExpr]) {
    for guard in guards {
        if let Some(decision) = completed_guard_decision(guard) {
            *guard = decision;
        }
    }
}

fn completed_guard_decision(expr: &CoreExpr) -> Option<CoreExpr> {
    match expr {
        CoreExpr::Cast {
            expr: inner,
            target_type,
        } => {
            completed_guard_decision(inner).or_else(|| completed_decision_value(expr, target_type))
        }
        CoreExpr::Call { function, args, .. } => guard_result_call(function, args),
        CoreExpr::RemoteCall {
            module,
            function,
            args,
            ..
        } if module == "std.core.GuardResult" => {
            guard_result_call(&format!("{module}.{function}"), args)
        }
        _ => None,
    }
}

/// A stored or computed completed guard is a tagged value, not a scalar
/// condition. Destructure it once, at the point where this guard runs.
fn completed_decision_value(expr: &CoreExpr, ty: &CoreType) -> Option<CoreExpr> {
    use crate::terlan_typeck::COMPLETED_GUARD_RESULT_TAG;

    match ty {
        CoreType::Tuple(items)
            if matches!(items.as_slice(),
            [CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag)),
             CoreTupleTypeElem::Field { ty: CoreType::Bool, .. } | CoreTupleTypeElem::Type(CoreType::Bool)]
                if tag == COMPLETED_GUARD_RESULT_TAG) => {}
        CoreType::Named(name)
            if matches!(
                name.as_str(),
                "std.core.GuardResult.Completed" | "std.core.GuardResult.Pure"
            ) => {}
        _ => return None,
    }
    let decision = "$aot_guard_decision";
    Some(CoreExpr::Let {
        bindings: vec![CoreLetBinding {
            pattern: CorePattern::Tuple(vec![
                CorePattern::Wildcard,
                CorePattern::Var(decision.into()),
            ]),
            value: expr.clone(),
        }],
        body: Box::new(CoreExpr::Var(decision.into())),
    })
}

fn guard_result_call(function: &str, args: &[CoreExpr]) -> Option<CoreExpr> {
    let function = function.strip_prefix("std.core.GuardResult.")?;
    match (function, args) {
        ("from_bool" | "value", [decision]) => completed_guard_decision(decision)
            .or_else(|| (function == "from_bool").then(|| decision.clone())),
        ("accept", []) => Some(CoreExpr::Atom("true".to_string())),
        ("reject", []) => Some(CoreExpr::Atom("false".to_string())),
        ("both" | "either", [left, right]) => Some(CoreExpr::BinaryOp {
            operator: if function == "both" { "and" } else { "or" }.to_string(),
            left: Box::new(completed_guard_decision(left)?),
            right: Box::new(completed_guard_decision(right)?),
        }),
        _ => None,
    }
}

/// Finds the completed list payload inside the nominal Effect or its expansion.
pub(crate) fn completed_effect_list_type(output: &CoreType) -> NativeIrResult<CoreType> {
    if let CoreType::Apply { constructor, args } = output {
        if constructor == EFFECT_CONTAINER && args.len() == 1 && list_element(&args[0]).is_some() {
            return Ok(args[0].clone());
        }
    }
    find_list_payload(output).ok_or_else(|| {
        format!(
            "error[native_ir.comprehension_effect]: `{}` has no completed List payload",
            output.contract_text()
        )
        .into()
    })
}

fn find_list_payload(ty: &CoreType) -> Option<CoreType> {
    if list_element(ty).is_some() {
        return Some(ty.clone());
    }
    match ty {
        CoreType::Apply { args, .. } | CoreType::Union(args) => {
            args.iter().find_map(find_list_payload)
        }
        CoreType::Tuple(items) => items.iter().find_map(|item| match item {
            CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => {
                find_list_payload(ty)
            }
        }),
        CoreType::Arrow {
            params,
            return_type,
        } => params
            .iter()
            .find_map(find_list_payload)
            .or_else(|| find_list_payload(return_type)),
        CoreType::Struct { fields, .. } => {
            fields.iter().find_map(|field| find_list_payload(&field.ty))
        }
        CoreType::Map(fields) => fields
            .iter()
            .find_map(|field| find_list_payload(&field.value)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(function: &str, value: CoreExpr) -> CoreExpr {
        CoreExpr::Call {
            function: function.into(),
            type_args: vec![],
            args: vec![value],
        }
    }

    #[test]
    fn completed_plans_keep_only_escaping_wrappers_in_long_chains() {
        let mut bindings = Vec::new();
        let mut reads = Vec::new();
        for i in 0..4096 {
            let name = format!("p{i}");
            bindings.push(CoreLetBinding {
                pattern: CorePattern::Var(name.clone()),
                value: call(EFFECT_SUCCEED, CoreExpr::Int(i)),
            });
            reads.push(call("std.core.Effect.run", CoreExpr::Var(name)));
        }
        reads.push(CoreExpr::Var("p1".into()));
        let mut expr = CoreExpr::Let {
            bindings,
            body: Box::new(CoreExpr::Tuple(reads)),
        };
        fold_completed_effect_runs(&mut expr);
        let CoreExpr::Let { bindings, body } = expr else {
            panic!()
        };
        let CoreExpr::Tuple(reads) = *body else {
            panic!()
        };
        assert_eq!(bindings.len(), 8192);
        assert_eq!(reads.last(), Some(&CoreExpr::Var("p1".into())));
        for (i, pair) in bindings.chunks_exact(2).enumerate() {
            let CorePattern::Var(alias) = &pair[0].pattern else {
                panic!()
            };
            assert_eq!(pair[0].value, CoreExpr::Int(i as i64));
            assert_eq!(reads[i], CoreExpr::Var(alias.clone()));
            let expected = if i == 1 {
                call(EFFECT_SUCCEED, reads[i].clone())
            } else {
                CoreExpr::Atom("Unit".into())
            };
            assert_eq!(pair[1].value, expected);
        }
    }
}
