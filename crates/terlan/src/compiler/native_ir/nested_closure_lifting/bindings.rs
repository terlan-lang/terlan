//! Preserve the callable contract when a binding escapes its defining expression.

use super::*;
use crate::terlan_typeck::CoreLetBinding;

pub(super) fn lift(
    bindings: &mut [CoreLetBinding],
    body: &mut CoreExpr,
    variables: &VariableTypes,
    environment: ClosureLiftEnvironment<'_>,
    generated: &mut Vec<CoreFunction>,
    ordinal: &mut u64,
) -> Result<VariableTypes, String> {
    let mut variables = variables.clone();
    // Calls name their callee separately; a variable occurrence means
    // a callable may be stored or passed onward. Conservatively retain
    // an owned closure for those uses, while immediate calls can still
    // use static beta reduction. This scan does not mutate the tree.
    let mut value_uses = std::collections::HashSet::new();
    let mut aliases = Vec::new();
    for binding in bindings.iter_mut() {
        if let (CorePattern::Var(name), CoreExpr::Var(source)) = (&binding.pattern, &binding.value)
        {
            aliases.push((name.clone(), source.clone()));
        } else {
            stored_callable_uses(&mut binding.value, &mut value_uses);
        }
    }
    let terminal_alias = matches!((bindings.last(), &*body),
    (Some(binding), CoreExpr::Var(name)) if matches!(&binding.pattern, CorePattern::Var(bound) if bound == name));
    if !terminal_alias {
        stored_callable_uses(body, &mut value_uses);
    }
    for (name, source) in aliases.into_iter().rev() {
        if value_uses.contains(&name) {
            value_uses.insert(source);
        }
    }
    for binding in bindings {
        // A named value can be stored by a source let or by the
        // temporaries that preserve argument evaluation order.
        // Keep direct calls static, but lift escaping references
        // with the exact signature of their selected declaration.
        let stored =
            matches!(&binding.pattern, CorePattern::Var(name) if value_uses.contains(name));
        if matches!(
            binding.value,
            CoreExpr::Var(_)
                | CoreExpr::If { .. }
                | CoreExpr::Case { .. }
                | CoreExpr::Tuple(_)
                | CoreExpr::List(_)
                | CoreExpr::Map(_)
                | CoreExpr::Array(_)
        ) {
            super::super::static_callable::resolve_named_values(
                &mut binding.value,
                environment.module,
                environment.arities,
                &variables,
            );
        }
        if let (false, CorePattern::Var(name), CoreExpr::RemoteFunRef { .. }) =
            (stored, &binding.pattern, &binding.value)
        {
            // The static call pass substitutes this exact declaration.
            variables.remove(name);
            continue;
        }
        let binding_type = infer_projected(&binding.value, &variables, environment);
        let expected_binding = if matches!(binding.value, CoreExpr::Lam { .. })
            && matches!(&binding.pattern, CorePattern::Var(_))
            && !stored
        {
            None
        } else {
            binding_type.as_ref()
        };
        rewrite(
            &mut binding.value,
            expected_binding,
            &variables,
            environment,
            generated,
            ordinal,
        )?;
        // A branch-local literal has no constructor call carrying its
        // specialization. Keep the application across closure conversion
        // so record layout collection and later field projections agree.
        if matches!(binding.value, CoreExpr::Case { .. } | CoreExpr::If { .. }) {
            if let Some(target_type @ CoreType::Apply { constructor, args }) = &binding_type {
                if let Some(record) =
                    constructor_record(constructor, args, environment.types, environment.module)
                {
                    if record.any_type(|ty| matches!(ty, CoreType::Arrow { .. })) {
                        let value =
                            std::mem::replace(&mut binding.value, CoreExpr::Tuple(Vec::new()));
                        binding.value = super::super::case_lowering::contextualize_control_result(
                            value,
                            target_type,
                        );
                    }
                }
            }
        }
        let ty = binding_type.or_else(|| infer_projected(&binding.value, &variables, environment));
        for name in
            super::super::expression::free_variable_analysis::pattern_bound_names(&binding.pattern)
        {
            variables.remove(&name);
        }
        if let Some(ty) = ty {
            bind_pattern_variables(&binding.pattern, &ty, &mut variables);
        }
    }
    Ok(variables)
}

/// Records value uses while leaving direct calls eligible for static lowering.
fn stored_callable_uses(expr: &mut CoreExpr, names: &mut std::collections::HashSet<String>) {
    match expr {
        CoreExpr::Var(name) => {
            names.insert(name.clone());
        }
        CoreExpr::FunctionCall { callee, args } if matches!(callee.as_ref(), CoreExpr::Var(_)) => {
            for arg in args {
                stored_callable_uses(arg, names);
            }
        }
        _ => crate::terlan_typeck::visit_core_expr_children_mut(expr, &mut |child| {
            stored_callable_uses(child, names);
        }),
    }
}
