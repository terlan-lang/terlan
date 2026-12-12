//! Constant defaults use the same singleton-name resolution as expressions.
use super::*;

pub(super) fn is_compile_time_default_expr(
    expr: &SyntaxExprOutput,
    ctx: &ExprInferContext<'_>,
    parameter_names: &HashSet<&str>,
) -> bool {
    // Resolve only names occurring in this default, rather than scanning every
    // visible alias for each parameter. Runtime parameters shadow aliases,
    // including parameters declared later in the same signature.
    let mut atoms = HashMap::new();
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        if expr.kind == SyntaxExprKind::Var {
            if let Some(name) = expr
                .text
                .as_deref()
                .filter(|name| !parameter_names.contains(name))
            {
                if let Some(Type::LiteralAtom(atom)) =
                    super::super::expression::infer_singleton_alias_value(name, ctx)
                {
                    atoms.insert(name.to_owned(), atom);
                }
            }
        }
        pending.extend(&expr.children);
        pending.extend(expr.fields.iter().map(|field| field.value.as_ref()));
        pending.extend(expr.let_guards.iter().flatten().map(|guard| guard.as_ref()));
        for clause in &expr.clauses {
            pending.push(&clause.body);
            if let Some(guard) = &clause.guard {
                pending.push(guard);
            }
        }
    }
    // Evaluation retains its existing operation restrictions and local scope.
    crate::value_lifecycle::expression_is_const_safe(expr, atoms)
}

#[cfg(test)]
#[path = "default_values_test.rs"]
mod tests;
