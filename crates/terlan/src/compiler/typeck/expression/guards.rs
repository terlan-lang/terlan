//! Branch-local type facts shared by inference and effect checking.

use super::*;

/// Only copy a borrowed scope when a true predicate can refine a binding.
/// Both effect checking and ordinary inference use this for conditional paths.
pub(super) fn guard_scope<'a>(
    condition: &SyntaxExprOutput,
    locals: &'a HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> std::borrow::Cow<'a, HashMap<String, Type>> {
    fn has_predicate(expr: &SyntaxExprOutput) -> bool {
        match expr.kind {
            SyntaxExprKind::Call => syntax_callee_name(expr) == Some("is_type"),
            SyntaxExprKind::BinaryOp if expr.operator.as_deref() == Some("and") => {
                expr.children.iter().any(has_predicate)
            }
            _ => false,
        }
    }
    let mut scoped = std::borrow::Cow::Borrowed(locals);
    if has_predicate(condition) {
        refine_by_syntax_guard(condition, scoped.to_mut(), ctx.aliases, subst);
    }
    scoped
}

/// Narrow only the guarded branch. Never constrain a generic variable in
/// every branch just because one runtime predicate could succeed.
pub(in crate::compiler::typeck) fn refine_by_syntax_guard(
    guard: &SyntaxExprOutput,
    locals: &mut HashMap<String, Type>,
    aliases: &HashMap<String, TypeAlias>,
    subst: &HashMap<TypeVarId, Type>,
) {
    // A successful conjunction proves both operands. Neither side of a
    // disjunction establishes a fact on every path to the body.
    if guard.kind == SyntaxExprKind::BinaryOp && guard.operator.as_deref() == Some("and") {
        if let [left, right] = guard.children.as_slice() {
            refine_by_syntax_guard(left, locals, aliases, subst);
            refine_by_syntax_guard(right, locals, aliases, subst);
        }
        return;
    }
    let [_, value, target] = guard.children.as_slice() else {
        return;
    };
    if guard.kind != SyntaxExprKind::Call
        || guard.remote.is_some()
        || syntax_callee_name(guard) != Some("is_type")
        || value.kind != SyntaxExprKind::Var
        || target.kind != SyntaxExprKind::Var
    {
        return;
    }
    let (Some(name), Some(target)) = (value.text.as_deref(), target.text.as_deref()) else {
        return;
    };
    if locals.contains_key(target) || locals.contains_key("is_type") {
        return;
    }
    let (Some(existing), Some(narrowed)) = (locals.get(name), guard_narrow_type(target)) else {
        return;
    };
    let actual = expand_type_aliases(&apply_subst(existing, subst), aliases);
    if matches!(actual, Type::Dynamic | Type::Term | Type::Var(_))
        || (actual == Type::Number && matches!(narrowed, Type::Int | Type::Float))
    {
        locals.insert(name.to_owned(), narrowed);
    } else if let Type::Union(arms) = &actual {
        // Preserve the exact finite subset when a numeric guard succeeds.
        if matches!(narrowed, Type::Int | Type::Float) && operators::is_numeric_operand(&actual) {
            let selected: Vec<_> = arms
                .iter()
                .filter_map(|arm| match arm {
                    Type::Number => Some(narrowed.clone()),
                    Type::LiteralInt(_) if narrowed == Type::Int => Some(arm.clone()),
                    arm if *arm == narrowed => Some(arm.clone()),
                    _ => None,
                })
                .collect();
            if !selected.is_empty() {
                locals.insert(name.to_owned(), normalize_union(selected));
            }
        }
    }
}
