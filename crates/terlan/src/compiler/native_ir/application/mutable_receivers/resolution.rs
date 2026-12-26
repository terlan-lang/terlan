//! Select receiver work before cloning nominal layouts and dispatch targets.

use super::*;
use std::cell::OnceCell;

/// Ordered guard and body positions for a single pass. Earlier rewrites may
/// change an expression but cannot insert or remove clauses in this pass.
#[derive(Default)]
pub(super) struct Plan {
    pub(super) visited: usize,
    pub(super) selected: Vec<Site>,
}

/// A declaration position is local to this one immutable inventory.
/// Duplicate module names and overloaded functions remain distinct.
pub(super) struct Site {
    pub(super) function: usize,
    clause: usize,
    guard: bool,
}

impl Site {
    pub(super) fn expression<'a>(
        &self,
        clauses: &'a mut [crate::terlan_typeck::CoreFunctionClause],
        command: bool,
    ) -> (&'a mut CoreExpr, ResultUse) {
        let clause = &mut clauses[self.clause];
        let (summary, usage) = if self.guard {
            (
                clause.guard.as_mut().expect("selected guard"),
                ResultUse::Value,
            )
        } else if command {
            (&mut clause.body, ResultUse::WriteBack)
        } else {
            (&mut clause.body, ResultUse::Value)
        };
        (
            summary.core_expr.as_mut().expect("selected expression"),
            usage,
        )
    }
}

/// Scan current expressions every time. Specialization can introduce
/// receivers, qualified commands or local declarations between passes.
pub(super) fn scan(cores: &[CoreModule]) -> Plan {
    let mutable = catalog::mutable_names(cores);
    let mut plan = Plan::default();
    let mut offset = 0;
    for core in cores {
        let names = OnceCell::new();
        let local = |name: &str, arity| {
            names
                .get_or_init(|| {
                    core.functions
                        .iter()
                        .map(|f| (f.name.as_str(), f.arity))
                        .collect::<HashSet<_>>()
                })
                .contains(&(name, arity))
        };
        for (index, function) in core.functions.iter().enumerate() {
            for (clause, item) in function.clauses.iter().enumerate() {
                let mut inspect = |expr: &CoreExpr, guard| {
                    if needs_resolution(expr, &local, &mutable) {
                        plan.selected.push(Site {
                            function: offset + index,
                            clause,
                            guard,
                        });
                    }
                    plan.visited += 1;
                };
                if let Some(expr) = item.guard.as_ref().and_then(|g| g.core_expr.as_ref()) {
                    inspect(expr, true);
                }
                if let Some(expr) = &item.body.core_expr {
                    inspect(expr, false);
                }
            }
        }
        offset += core.functions.len();
    }
    plan
}

pub(super) fn needs_resolution(
    expr: &CoreExpr,
    local: &impl Fn(&str, usize) -> bool,
    names: &HashMap<String, Vec<usize>>,
) -> bool {
    let mutable = |name: &str, arity| {
        names
            .get(name)
            .is_some_and(|arities| arities.contains(&arity))
    };
    crate::compiler::native_ir::application_calls::any_expression(expr, &mut |item| match item {
        CoreExpr::MutableReceiverCall { .. } => true,
        CoreExpr::RemoteCall {
            module,
            function,
            args,
            ..
        } => module == "__receiver__" || mutable(function, args.len()),
        CoreExpr::Call { function, args, .. } if !args.is_empty() => {
            match function.rsplit_once('.') {
                Some((owner, method)) => owner == "__receiver__" || mutable(method, args.len()),
                None => mutable(function, args.len()) || !local(function, args.len()),
            }
        }
        _ => false,
    })
}
