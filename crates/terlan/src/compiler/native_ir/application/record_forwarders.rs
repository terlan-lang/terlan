//! Closed-image inlining for exact, evaluation-preserving forwarders.

use std::collections::{HashMap, HashSet};

use super::super::QualifiedFunctionIdentity;
use crate::terlan_typeck::{
    visit_core_expr_mut, CoreExpr, CoreFunction, CoreModule, CorePattern, CoreRecordExprField,
    CoreType,
};

#[cfg(test)]
#[path = "record_forwarders_test.rs"]
mod tests;

#[derive(Clone)]
pub(in crate::compiler::native_ir) struct RecordForwarder {
    result: Option<Box<CoreType>>,
    fields: Vec<(String, bool)>,
    record: String,
}

enum DirectForwarder {
    Identity,
    Record(RecordForwarder),
    Call(String),
}

pub(super) fn inline_record_forwarders(cores: &mut [CoreModule]) {
    let forwarders = cores
        .iter()
        .flat_map(|core| {
            core.functions.iter().filter_map(move |function| {
                if crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic(
                    &core.module,
                    &function.name,
                    function.arity,
                )
                .is_some()
                {
                    return None;
                }
                direct_forwarder(function).map(|forwarder| {
                    (
                        (core.module.clone(), function.name.clone(), function.arity),
                        forwarder,
                    )
                })
            })
        })
        .collect::<HashMap<_, _>>();
    let resolved = resolve_forwarders(&forwarders);
    if resolved.is_empty() {
        return;
    }
    for core in cores {
        for function in &mut core.functions {
            for clause in &mut function.clauses {
                if let Some(guard) = &mut clause.guard {
                    if let Some(expr) = &mut guard.core_expr {
                        rewrite(expr, &core.module, &resolved);
                    }
                }
                if let Some(expr) = &mut clause.body.core_expr {
                    rewrite(expr, &core.module, &resolved);
                }
            }
        }
    }
}

fn direct_forwarder(function: &CoreFunction) -> Option<DirectForwarder> {
    identity_forwarder(function)
        .then_some(DirectForwarder::Identity)
        // Keep nullary calls observable to source coverage.
        .or_else(|| {
            RecordForwarder::recognize(function)
                .filter(|forwarder| !forwarder.fields.is_empty())
                .map(DirectForwarder::Record)
        })
        .or_else(|| call_forwarder(function).map(DirectForwarder::Call))
}

/// Exact call forwarding evaluates every argument once, in declaration order.
fn call_forwarder(function: &CoreFunction) -> Option<String> {
    let [clause] = function.clauses.as_slice() else {
        return None;
    };
    if clause.guard.is_some() || clause.core_patterns.len() != function.params.len()
        || !clause.core_patterns.iter().zip(&function.params).all(|(pattern, param)| matches!(pattern, Some(CorePattern::Var(name)) if name == &param.name)) {
        return None;
    }
    let CoreExpr::Call {
        function: target,
        args,
        ..
    } = clause.body.core_expr.as_ref()?
    else {
        return None;
    };
    (args.len() == function.params.len()
        && args
            .iter()
            .zip(&function.params)
            .all(|(arg, param)| matches!(arg, CoreExpr::Var(name) if name == &param.name)))
    .then(|| target.clone())
}

type Target<'a> = (&'a str, &'a str, usize);

/// Walk backwards from proven values. Each exact call has one successor,
/// so it can be reached at most once. Cycles and chains ending at unknown
/// functions have no seed and keep their original calls.
fn resolve_forwarders(
    forwarders: &HashMap<QualifiedFunctionIdentity, DirectForwarder>,
) -> HashMap<Target<'_>, &DirectForwarder> {
    let mut callers = HashMap::<Target<'_>, Vec<Target<'_>>>::new();
    let mut work = Vec::new();
    for ((module, function, arity), forwarder) in forwarders {
        let target = (module.as_str(), function.as_str(), *arity);
        match forwarder {
            DirectForwarder::Call(next) => {
                let (owner, name) = next.rsplit_once('.').unwrap_or((module, next));
                callers
                    .entry((owner, name, *arity))
                    .or_default()
                    .push(target);
            }
            value => work.push((target, value)),
        }
    }
    let mut resolved = HashMap::new();
    while let Some((target, value)) = work.pop() {
        let previous = resolved.insert(target, value);
        debug_assert!(previous.is_none());
        if let Some(incoming) = callers.remove(&target) {
            work.extend(incoming.into_iter().map(|caller| (caller, value)));
        }
    }
    resolved
}

/// An exact unary identity wrapper may be erased without changing argument
/// evaluation. Besides avoiding a redundant native call, doing so exposes the
/// wrapped call's true tail position to termination and suspension analysis.
fn identity_forwarder(function: &CoreFunction) -> bool {
    let [parameter] = function.params.as_slice() else {
        return false;
    };
    let [clause] = function.clauses.as_slice() else {
        return false;
    };
    clause.guard.is_none()
        && matches!(
            clause.core_patterns.as_slice(),
            [Some(CorePattern::Var(name))] if name == &parameter.name
        )
        && matches!(
            clause.body.core_expr.as_ref(),
            Some(CoreExpr::Var(name)) if name == &parameter.name
        )
}

impl RecordForwarder {
    pub(in crate::compiler::native_ir) fn recognize(function: &CoreFunction) -> Option<Self> {
        let [clause] = function.clauses.as_slice() else {
            return None;
        };
        let CoreExpr::RecordConstruct { name, fields } = clause.body.core_expr.as_ref()? else {
            return None;
        };
        if clause.guard.is_some()
            || clause.core_patterns.len() != function.params.len()
            || fields.len() != function.params.len()
        {
            return None;
        }
        let mut used = HashSet::new();
        for ((pattern, field), param) in clause
            .core_patterns
            .iter()
            .zip(fields)
            .zip(&function.params)
        {
            let (Some(CorePattern::Var(binding)), CoreExpr::Var(value)) = (pattern, &field.value)
            else {
                return None;
            };
            if binding != &param.name || value != binding || !used.insert(binding) {
                return None;
            }
        }
        Some(Self {
            result: function
                .core_return_type
                .as_ref()
                .filter(|ty| matches!(ty, CoreType::Apply { .. }))
                .cloned()
                .map(Box::new),
            fields: fields
                .iter()
                .map(|field| (field.key.clone(), field.required))
                .collect(),
            record: name.clone(),
        })
    }

    /// A record literal contains only its owner and fields. Keep its checked
    /// application so inlining cannot erase type arguments or phantom roles.
    pub(in crate::compiler::native_ir) fn instantiate(
        &self,
        values: impl ExactSizeIterator<Item = CoreExpr>,
        specialize: impl FnOnce(&CoreType) -> CoreType,
    ) -> CoreExpr {
        debug_assert_eq!(self.fields.len(), values.len());
        let record = CoreExpr::RecordConstruct {
            name: self.record.clone(),
            fields: self
                .fields
                .iter()
                .cloned()
                .zip(values)
                .map(|((key, required), value)| CoreRecordExprField {
                    key,
                    required,
                    value,
                })
                .collect(),
        };
        match self.result.as_deref() {
            Some(result) => CoreExpr::Cast {
                expr: Box::new(record),
                target_type: specialize(result),
            },
            None => record,
        }
    }
}

fn rewrite(expr: &mut CoreExpr, module: &str, forwarders: &HashMap<Target<'_>, &DirectForwarder>) {
    // The shared postorder visitor rewrites each argument before its caller.
    visit_core_expr_mut(expr, &mut |node| {
        let CoreExpr::Call { function, args, .. } = node else {
            return;
        };
        let (owner, name) = function.rsplit_once('.').unwrap_or((module, function));
        let Some(forwarder) = forwarders.get(&(owner, name, args.len())) else {
            return;
        };
        let values = std::mem::take(args);
        *node = match forwarder {
            DirectForwarder::Identity => values
                .into_iter()
                .next()
                .expect("identity forwarders have exactly one argument"),
            DirectForwarder::Record(forwarder) => {
                forwarder.instantiate(values.into_iter(), CoreType::clone)
            }
            DirectForwarder::Call(_) => unreachable!("resolved forwarders terminate at values"),
        };
    });
}
