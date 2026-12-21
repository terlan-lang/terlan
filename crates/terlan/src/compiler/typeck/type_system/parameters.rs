//! A declaration must hold for every instantiation of its type parameters.

use super::{apply_subst, pretty_type, HashMap, Type, TypeVarId};

/// A fresh inference variable may stand for a parameter. A concrete type or
/// a variable shared by two parameters would narrow the declared contract.
pub(in super::super) fn check_parameter_independence(
    parameters: &HashMap<TypeVarId, &str>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    if subst.is_empty() || parameters.keys().all(|id| !subst.contains_key(id)) {
        return Ok(());
    }
    let mut ids = parameters.keys().copied().collect::<Vec<_>>();
    ids.sort_unstable();
    let mut resolved = HashMap::new();
    for id in ids {
        let name = parameters[&id];
        let ty = apply_subst(&Type::Var(id), subst);
        let Type::Var(variable) = ty else {
            return Err(format!(
                "expected generic parameter `{name}` to remain independent, found {}",
                pretty_type(&ty)
            ));
        };
        if let Some(other) = resolved.insert(variable, name) {
            return Err(format!(
                "generic parameters `{other}` and `{name}` must remain independent"
            ));
        }
    }
    Ok(())
}

/// Keep receiver inference and explicit arguments in the same first-use
/// order, excluding variables bound by nested existentials.
pub(in super::super) fn collect_type_vars_in_order(ty: &Type, vars: &mut Vec<TypeVarId>) {
    collect_type_vars_in_order_excluding(ty, vars, &[]);
}

fn collect_type_vars_in_order_excluding(
    ty: &Type,
    vars: &mut Vec<TypeVarId>,
    excluded: &[TypeVarId],
) {
    match ty {
        Type::Var(id) => {
            if !excluded.contains(id) && !vars.contains(id) {
                vars.push(*id);
            }
        }
        Type::Apply { constructor, args } => {
            if !excluded.contains(constructor) && !vars.contains(constructor) {
                vars.push(*constructor);
            }
            for arg in args {
                collect_type_vars_in_order_excluding(arg, vars, excluded);
            }
        }
        Type::Existential { params, body } => {
            let mut nested_excluded = excluded.to_vec();
            nested_excluded.extend(params);
            collect_type_vars_in_order_excluding(body, vars, &nested_excluded);
        }
        Type::List(inner) => collect_type_vars_in_order_excluding(inner, vars, excluded),
        Type::Tuple(items) | Type::Union(items) => {
            for item in items {
                collect_type_vars_in_order_excluding(item, vars, excluded);
            }
        }
        Type::Map(fields) => {
            for field in fields {
                collect_type_vars_in_order_excluding(&field.value, vars, excluded);
            }
        }
        Type::Array { size, elem } => {
            if let crate::terlan_typeck::types::ArraySize::Param(id) = size {
                if !excluded.contains(id) && !vars.contains(id) {
                    vars.push(*id);
                }
            }
            collect_type_vars_in_order_excluding(elem, vars, excluded);
        }
        Type::Named { args, .. } => {
            for arg in args {
                collect_type_vars_in_order_excluding(arg, vars, excluded);
            }
        }
        Type::Function { params, ret } => {
            for param in params {
                collect_type_vars_in_order_excluding(param, vars, excluded);
            }
            collect_type_vars_in_order_excluding(ret, vars, excluded);
        }
        Type::Callable {
            params,
            ret,
            effects,
        } => {
            for param in params {
                collect_type_vars_in_order_excluding(param, vars, excluded);
            }
            collect_type_vars_in_order_excluding(ret, vars, excluded);
            collect_type_vars_in_order_excluding(effects, vars, excluded);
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
        | Type::Placeholder
        | Type::LiteralAtom(_)
        | Type::LiteralInt(_)
        | Type::LiteralBool(_) => {}
    }
}
