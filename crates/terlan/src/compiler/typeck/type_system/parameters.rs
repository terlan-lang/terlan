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
