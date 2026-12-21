//! Preserve the distinction between qualified function values and receivers.
use super::*;
use crate::terlan_typeck::checked_receiver_calls::{function_value, FunctionValue};

pub(super) fn imported_callee(
    expr: &SyntaxExprOutput,
    imports: &HashMap<String, Vec<ImportedFunctionTarget>>,
    bound: &std::collections::HashSet<String>,
    invoked_arity: Option<usize>,
) -> Option<FunctionValue> {
    let name = expr.text.as_deref()?;
    if expr.kind == SyntaxExprKind::Var && !bound.contains(name) {
        if let Some(selected) = function_value(expr) {
            return Some(selected);
        }
        let [target] = imports.get(name)?.as_slice() else {
            return None;
        };
        return Some(FunctionValue {
            module: target.module.clone(),
            function: target.function.clone(),
            arity: target.arity?,
        });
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
    let selected = function_value(expr);
    let mut candidates = targets.iter().filter(|target| {
        selected.as_ref().is_none_or(|value| {
            target.arity == Some(value.arity)
                && target.module == value.module
                && target.function == value.function
        })
    });
    let target = candidates.next()?;
    let arity = target.arity?;
    // A singleton import can also name its provider. In One.method(x),
    // method/2 takes One as its first argument. Rewriting that field to
    // a function value would discard One and leave a one-argument call.
    if candidates.next().is_some() || invoked_arity.is_some_and(|count| count != arity) {
        return None;
    }
    Some(FunctionValue {
        module: target.module.clone(),
        function: target.function.clone(),
        arity,
    })
}
