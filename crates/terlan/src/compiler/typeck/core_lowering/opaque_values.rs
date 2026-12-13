//! Erase checked, representation-bearing opaque constructors inside their owner.

use super::*;

pub(super) fn lower(
    module: &SyntaxModuleOutput,
    constructors: &[CoreConstructorDecl],
    clauses: &mut HashMap<CoreCallableSignature, Vec<CoreFunctionClause>>,
) {
    let owners = constructors
        .iter()
        .filter_map(|decl| {
            let implementation = decl.implementation.as_ref()?;
            Some((implementation.function.as_str(), decl.name.as_str()))
        })
        .collect::<HashMap<_, _>>();
    let explicit = owners.values().copied().collect::<HashSet<_>>();
    let aliases = collect_syntax_type_aliases(module)
        .into_iter()
        .filter(|(_, alias)| {
            alias.is_opaque && alias.params.is_empty() && !matches!(alias.body, Type::Dynamic)
        })
        .map(|(name, _)| name)
        .collect::<HashSet<_>>();
    if aliases.is_empty() {
        return;
    }
    for ((function, _, _), bodies) in clauses {
        let owner = owners.get(function.as_str()).copied();
        let represents = |name: &str| {
            aliases.contains(name) && (!explicit.contains(name) || owner == Some(name))
        };
        for clause in bodies {
            if let Some(guard) = &mut clause.guard {
                lower_summary(guard, &represents);
            }
            lower_summary(&mut clause.body, &represents);
        }
    }
}

fn lower_summary(summary: &mut CoreExprSummary, represents: &impl Fn(&str) -> bool) {
    for child in &mut summary.children {
        lower_summary(child, represents);
    }
    if let Some(expr) = &mut summary.core_expr {
        crate::terlan_typeck::core_ir::visit_core_expr_mut(expr, &mut |expr| {
            let CoreExpr::ConstructorCall {
                constructor,
                constructor_identity: None,
                type_args,
                args,
            } = expr
            else {
                return;
            };
            if !represents(constructor) || !type_args.is_empty() || args.len() != 1 {
                return;
            }
            // Type checking has validated the representation argument. A cast
            // retains the nominal result until ordinary opaque-alias expansion.
            *expr = CoreExpr::Cast {
                target_type: CoreType::Named(constructor.clone()),
                expr: Box::new(args.remove(0)),
            };
        });
    }
}
