//! Transport persistent receiver replacements across lexical branch joins.
use super::*;
use crate::compiler::native_ir::static_callable::rename_free_variables;
use crate::terlan_typeck::CoreLetBinding;
use std::collections::BTreeSet;

/// Commands rebind a lexical variable and yield Unit. An arm must return both
/// its public value and each changed outer owner. Untaken updates contribute
/// the incoming owner. A deterministic order keeps all arm layouts identical.
pub(in crate::compiler::native_ir) fn thread_owners(
    binding: &mut CoreLetBinding,
    locals: &HashMap<String, CoreType>,
    receiver: impl Fn(&CoreExpr) -> Option<String>,
) {
    let mut branch = &binding.value;
    while let CoreExpr::Cast { expr, .. } = branch {
        branch = expr;
    }
    if !matches!(branch, CoreExpr::If { .. } | CoreExpr::Case { .. }) {
        return;
    }
    let mut owners = writes(branch, &receiver);
    remove_bound(&mut owners, &binding.pattern);
    if owners.is_empty() {
        return;
    }

    // Private names prevent a same-named pattern or local in another arm from
    // escaping the branch. Only free uses of the outer owner are renamed.
    let mut renames = HashMap::new();
    let mut copies = Vec::new();
    let mut outputs = Vec::new();
    for owner in &owners {
        let mut local = format!("$branch_{owner}");
        while locals.contains_key(&local) {
            local.push('$');
        }
        renames.insert(owner.clone(), local.clone());
        copies.push(CoreLetBinding {
            pattern: CorePattern::Var(local.clone()),
            value: CoreExpr::Var(owner.clone()),
        });
        outputs.push(CoreExpr::Var(local));
    }
    let mut branch = rename_free_variables(&binding.value, &renames, &mut HashSet::new());
    return_owners(&mut branch, &outputs, &mut Vec::new());
    binding.value = CoreExpr::Let {
        bindings: copies,
        body: Box::new(branch),
    };
    let value = std::mem::replace(&mut binding.pattern, CorePattern::Wildcard);
    binding.pattern = CorePattern::Tuple(
        std::iter::once(value)
            .chain(owners.into_iter().map(CorePattern::Var))
            .collect(),
    );
}

/// Follow only sequence and result positions. Lambda bodies own their
/// captures. Pattern bindings and ordinary let bindings start a new scope.
fn writes(expr: &CoreExpr, receiver: &impl Fn(&CoreExpr) -> Option<String>) -> BTreeSet<String> {
    match expr {
        CoreExpr::Cast { expr, .. } => writes(expr, receiver),
        CoreExpr::If { clauses } => clauses
            .iter()
            .flat_map(|clause| writes(&clause.body, receiver))
            .collect(),
        CoreExpr::Case { clauses, .. } => clauses
            .iter()
            .flat_map(|clause| {
                let mut owners = writes(&clause.body, receiver);
                remove_bound(&mut owners, &clause.pattern);
                owners
            })
            .collect(),
        CoreExpr::Let { bindings, body } => {
            let mut owners = writes(body, receiver);
            for binding in bindings.iter().rev() {
                remove_bound(&mut owners, &binding.pattern);
                owners.extend(writes(&binding.value, receiver));
            }
            owners
        }
        _ => receiver(expr).into_iter().collect(),
    }
}

fn remove_bound(owners: &mut BTreeSet<String>, pattern: &CorePattern) {
    if !owners.is_empty() {
        pattern.visit_bindings(|name, _| {
            owners.remove(name);
        });
    }
}

/// Keep each replacement inside the arm's lexical scope until its value
/// has been evaluated exactly once, including across suspension.
fn return_owners(expr: &mut CoreExpr, outputs: &[CoreExpr], casts: &mut Vec<CoreType>) {
    match expr {
        // Checked conversions describe only the source result. Carry them
        // down to that field, leaving the private owner slots unconverted.
        CoreExpr::Cast {
            expr: inner,
            target_type,
        } => {
            casts.push(target_type.clone());
            return_owners(inner, outputs, casts);
            casts.pop();
            *expr = std::mem::replace(inner.as_mut(), CoreExpr::Atom("Unit".into()));
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                return_owners(&mut clause.body, outputs, casts);
            }
        }
        CoreExpr::Case { clauses, .. } => {
            for clause in clauses {
                return_owners(&mut clause.body, outputs, casts);
            }
        }
        CoreExpr::Let { body, .. } => return_owners(body, outputs, casts),
        _ => {
            let value = std::mem::replace(expr, CoreExpr::Atom("Unit".into()));
            let result = "$branch_result".to_string();
            let checked =
                casts
                    .iter()
                    .rev()
                    .fold(CoreExpr::Var(result.clone()), |expr, target_type| {
                        CoreExpr::Cast {
                            expr: Box::new(expr),
                            target_type: target_type.clone(),
                        }
                    });
            let mut fields = vec![checked];
            fields.extend_from_slice(outputs);
            *expr = CoreExpr::Let {
                bindings: vec![CoreLetBinding {
                    pattern: CorePattern::Var(result),
                    value,
                }],
                body: Box::new(CoreExpr::Tuple(fields)),
            };
        }
    }
}
