//! Closed-image inlining for exact, evaluation-preserving forwarders.

use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{
    CoreExpr, CoreFunction, CoreModule, CorePattern, CoreRecordExprField, CoreType,
};

#[derive(Clone)]
pub(in crate::compiler::native_ir) struct RecordForwarder {
    result: Option<Box<CoreType>>,
    fields: Vec<(String, bool)>,
    record: String,
}

#[derive(Clone)]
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
    let forwarders = forwarders
        .keys()
        .filter_map(|target| {
            resolved_forwarder(target.clone(), &forwarders)
                .cloned()
                .map(|resolved| (target.clone(), resolved))
        })
        .collect::<HashMap<_, _>>();
    for core in cores {
        let module = core.module.clone();
        for function in &mut core.functions {
            for clause in &mut function.clauses {
                if let Some(guard) = &mut clause.guard {
                    if let Some(expr) = &mut guard.core_expr {
                        rewrite(expr, &module, &forwarders);
                    }
                }
                if let Some(expr) = &mut clause.body.core_expr {
                    rewrite(expr, &module, &forwarders);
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

fn resolved_forwarder(
    mut target: (String, String, usize),
    forwarders: &HashMap<(String, String, usize), DirectForwarder>,
) -> Option<&DirectForwarder> {
    let mut visited = HashSet::new();
    loop {
        if !visited.insert(target.clone()) {
            return None;
        }
        match forwarders.get(&target)? {
            DirectForwarder::Call(next) => {
                let (module, name) = next
                    .rsplit_once('.')
                    .map_or((target.0.as_str(), next.as_str()), |pair| pair);
                target = (module.to_string(), name.to_string(), target.2);
            }
            resolved => return Some(resolved),
        }
    }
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

fn rewrite(
    expr: &mut CoreExpr,
    module: &str,
    forwarders: &HashMap<(String, String, usize), DirectForwarder>,
) {
    match expr {
        CoreExpr::Call { function, args, .. } => {
            for arg in args.iter_mut() {
                rewrite(arg, module, forwarders);
            }
            let target = function
                .rsplit_once('.')
                .map(|(module, function)| (module.to_string(), function.to_string(), args.len()))
                .unwrap_or_else(|| (module.to_string(), function.clone(), args.len()));
            let Some(forwarder) = forwarders.get(&target) else {
                return;
            };
            let values = std::mem::take(args);
            *expr = match forwarder {
                DirectForwarder::Identity => values
                    .into_iter()
                    .next()
                    .expect("identity forwarders have exactly one argument"),
                DirectForwarder::Record(forwarder) => {
                    forwarder.instantiate(values.into_iter(), CoreType::clone)
                }
                DirectForwarder::Call(_) => unreachable!("resolved forwarders terminate at values"),
            };
        }
        CoreExpr::RemoteCall { args, .. } | CoreExpr::ConstructorCall { args, .. } => {
            rewrite_many(args, module, forwarders)
        }
        CoreExpr::Intrinsic(call) => rewrite_many(&mut call.args, module, forwarders),
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            rewrite_many(items, module, forwarders)
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        }
        | CoreExpr::BinaryOp {
            left: head,
            right: tail,
            ..
        } => {
            rewrite(head, module, forwarders);
            rewrite(tail, module, forwarders);
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            rewrite(expr, module, forwarders);
            for generator in generators {
                rewrite(&mut generator.source, module, forwarders);
            }
            rewrite_many(guards, module, forwarders);
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                rewrite(&mut field.value, module, forwarders);
            }
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                rewrite(&mut field.value, module, forwarders);
            }
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            rewrite(base, module, forwarders);
            for field in fields {
                rewrite(&mut field.value, module, forwarders);
            }
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::Cast { expr: base, .. }
        | CoreExpr::UnaryOp { operand: base, .. }
        | CoreExpr::Lam { body: base, .. } => rewrite(base, module, forwarders),
        CoreExpr::Let { bindings, body } => {
            for binding in bindings {
                rewrite(&mut binding.value, module, forwarders);
            }
            rewrite(body, module, forwarders);
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                rewrite(&mut clause.condition, module, forwarders);
                rewrite(&mut clause.body, module, forwarders);
            }
        }
        CoreExpr::Case { scrutinee, clauses } => {
            rewrite(scrutinee, module, forwarders);
            for clause in clauses {
                if let Some(guard) = &mut clause.guard {
                    rewrite(guard, module, forwarders);
                }
                rewrite(&mut clause.body, module, forwarders);
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            rewrite(body, module, forwarders);
            for clause in of_clauses.iter_mut().chain(catch_clauses) {
                if let Some(guard) = &mut clause.guard {
                    rewrite(guard, module, forwarders);
                }
                rewrite(&mut clause.body, module, forwarders);
            }
            if let Some(after) = after_clause {
                rewrite(&mut after.trigger, module, forwarders);
                rewrite(&mut after.body, module, forwarders);
            }
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            rewrite_many(args, module, forwarders);
            rewrite(record, module, forwarders);
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            rewrite(receiver, module, forwarders);
            rewrite_many(args, module, forwarders);
        }
        CoreExpr::FunctionCall { callee, args } => {
            rewrite(callee, module, forwarders);
            rewrite_many(args, module, forwarders);
        }
        CoreExpr::SqlQuery { parameters, .. } => rewrite_many(parameters, module, forwarders),
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
}

fn rewrite_many(
    expressions: &mut [CoreExpr],
    module: &str,
    forwarders: &HashMap<(String, String, usize), DirectForwarder>,
) {
    for expression in expressions {
        rewrite(expression, module, forwarders);
    }
}
