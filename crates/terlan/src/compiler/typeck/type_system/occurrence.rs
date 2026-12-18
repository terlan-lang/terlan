//! Occurs checks for unification and structural trait inference.

use super::{ArraySize, HashMap, Type, TypeVarId};
use std::collections::HashSet;

/// Follow only the reachable bindings. Materializing a fully substituted
/// tree at each node repeats work and can exhaust a compiler worker's stack.
pub(in crate::compiler::typeck) fn occurs(
    var: TypeVarId,
    value: &Type,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    enum Visit<'a> {
        Node(&'a Type),
        Variable(TypeVarId),
        LeaveScope(usize, usize),
    }
    use Visit::*;

    let mut work = vec![Node(value)];
    let mut bound = Vec::new();
    let mut visited = HashSet::new();
    let mut scope = 0;
    let mut next_scope = 0;
    while let Some(step) = work.pop() {
        let ty = match step {
            Node(ty) => ty,
            Variable(id) => {
                if bound.contains(&id) {
                    continue;
                }
                if id == var {
                    return true;
                }
                if let Some(binding) = subst.get(&id) {
                    // A binding visited under a quantifier need not give
                    // the same answer when visited outside that scope.
                    if !visited.insert((scope, id)) {
                        continue;
                    }
                    work.push(Node(binding));
                }
                continue;
            }
            LeaveScope(len, parent) => {
                scope = parent;
                bound.truncate(len);
                continue;
            }
        };
        match ty {
            Type::Var(id) => work.push(Variable(*id)),
            Type::Apply { constructor, args } => {
                work.push(Variable(*constructor));
                work.extend(args.iter().map(Node));
            }
            Type::Existential { params, body } => {
                work.push(LeaveScope(bound.len(), scope));
                next_scope += 1;
                scope = next_scope;
                bound.extend_from_slice(params);
                work.push(Node(body));
            }
            Type::Array { size, elem } => {
                if let ArraySize::Param(id) = size {
                    work.push(Variable(*id));
                }
                work.push(Node(elem));
            }
            Type::List(item) => work.push(Node(item)),
            Type::Tuple(items) | Type::Union(items) | Type::Named { args: items, .. } => {
                work.extend(items.iter().map(Node));
            }
            Type::Map(fields) => work.extend(fields.iter().map(|field| Node(&field.value))),
            Type::Function { params, ret } | Type::Callable { params, ret, .. } => {
                work.extend(params.iter().map(Node));
                work.push(Node(ret));
                if let Type::Callable { effects, .. } = ty {
                    work.push(Node(effects));
                }
            }
            Type::Int
            | Type::Float
            | Type::Number
            | Type::Binary
            | Type::Atom
            | Type::Bool
            | Type::Term
            | Type::Dynamic
            | Type::Never
            | Type::LiteralAtom(_)
            | Type::LiteralInt(_)
            | Type::LiteralBool(_)
            | Type::Placeholder => {}
        }
    }
    false
}

#[cfg(test)]
#[path = "occurrence_test.rs"]
mod tests;
