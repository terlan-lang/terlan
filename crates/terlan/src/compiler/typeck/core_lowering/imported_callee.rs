//! Preserve the distinction between qualified function values and receivers.
use super::*;

pub(super) fn imported_callee<'a>(
    expr: &SyntaxExprOutput,
    imports: &'a HashMap<String, Vec<ImportedFunctionTarget>>,
    bound: &std::collections::HashSet<String>,
    invoked_arity: Option<usize>,
) -> Option<(&'a ImportedFunctionTarget, usize)> {
    let name = expr.text.as_deref()?;
    if expr.kind == SyntaxExprKind::Var && !bound.contains(name) {
        let [target] = imports.get(name)?.as_slice() else {
            return None;
        };
        return Some((target, target.arity?));
    }
    if expr.kind != SyntaxExprKind::FieldAccess {
        return None;
    }
    let base = expr.children.first()?;
    if !matches!(base.kind, SyntaxExprKind::Var | SyntaxExprKind::Atom) {
        return None;
    }
    let alias = base
        .text
        .as_deref()
        .filter(|alias| !bound.contains(*alias))?;
    let targets = imports.get(&format!("{alias}.{name}"))?;
    let selected = crate::terlan_typeck::checked_receiver_calls::member_arity(expr);
    let mut candidates = targets
        .iter()
        .filter(|target| selected.is_none() || target.arity == selected);
    let target = candidates.next()?;
    let arity = target.arity?;
    // A singleton import can also name its provider. In One.method(x),
    // method/2 takes One as its first argument. Rewriting that field to
    // a function value would discard One and leave a one-argument call.
    if candidates.next().is_some() || invoked_arity.is_some_and(|count| count != arity) {
        return None;
    }
    Some((target, arity))
}
