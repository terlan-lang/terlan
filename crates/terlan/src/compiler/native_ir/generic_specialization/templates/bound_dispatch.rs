//! Preserve implementation arguments that are absent from method parameters.

use super::*;
use crate::terlan_typeck::{
    bound_trait_dispatch_name, bound_trait_dispatch_owner, visit_core_expr_mut,
};

impl CallableTemplates {
    /// Once the caller is specialized its bounds can distinguish methods
    /// with identical receiver and argument types. Retain the checked trait
    /// identity so ordinary visibility and method specialization still apply.
    pub(in crate::compiler::native_ir::generic_specialization) fn bind_trait_instances(
        &self,
        function: &mut CoreFunction,
        template: &CoreFunction,
        values: &HashMap<String, CoreType>,
    ) {
        if template.generic_bounds.is_empty() {
            return;
        }
        let mut bind = |expr: &mut CoreExpr| {
            let CoreExpr::Call { function, args, .. } = expr else {
                return;
            };
            let Some((owner, method)) = function.rsplit_once('.') else {
                return;
            };
            let Some(owner) = bound_trait_dispatch_name(owner) else {
                return;
            };
            let short = owner.rsplit('.').next().unwrap_or(owner);
            let mut bounds = template.generic_bounds.iter().filter(|ty| {
                matches!(ty, CoreType::Apply { constructor, .. }
                    if constructor == owner || constructor == short)
            });
            let Some(bound) = bounds.next() else {
                return;
            };
            if bounds.next().is_some() {
                return;
            }
            let required = substitute(bound, &template.generic_params, values);
            if contains_generic_parameter(&required, &template.generic_params) {
                return;
            }
            if let Some(selected) = self.bound_method(owner, method, args.len(), &required) {
                *function = format!("{}.{method}", bound_trait_dispatch_owner(&selected));
            }
        };
        for clause in &mut function.clauses {
            if let Some(guard) = clause
                .guard
                .as_mut()
                .and_then(|guard| guard.core_expr.as_mut())
            {
                visit_core_expr_mut(guard, &mut bind);
            }
            if let Some(body) = &mut clause.body.core_expr {
                visit_core_expr_mut(body, &mut bind);
            }
        }
    }

    fn bound_method(
        &self,
        owner: &str,
        method: &str,
        arity: usize,
        required: &CoreType,
    ) -> Option<String> {
        let candidates = self
            .conformances
            .get(owner)
            .or_else(|| self.conformances.get(owner.rsplit('.').next()?))?;
        if candidates.len() < 2 {
            return None;
        }
        // Keep ordinary receiver inference for distinct implementation owners.
        // Only a shared receiver needs the remaining trait arguments.
        let CoreType::Apply { args, .. } = required else {
            return None;
        };
        let receiver = args.first()?;
        let mut providers = candidates.iter().filter(|candidate| {
            let CoreType::Apply { args, .. } = &candidate.instance else {
                return false;
            };
            args.first().is_some_and(|ty| {
                unify(ty, receiver, &candidate.generic_params, &mut HashMap::new()).is_ok()
            })
        });
        providers.nth(1)?;
        let mut matching = candidates.iter().filter(|candidate| {
            unify(
                &candidate.instance,
                required,
                &candidate.generic_params,
                &mut HashMap::new(),
            )
            .is_ok()
        });
        let selected = matching.next()?;
        if matching.next().is_some() {
            return None;
        }
        let CoreType::Apply { args, .. } = &selected.declared else {
            return None;
        };
        // The conformance uses source names, while method identities qualify
        // imported types. Match before expansion so distinct aliases cannot
        // collapse to the same declaration.
        let mut identities = self
            .functions
            .values()
            .flatten()
            .filter(|candidate| candidate.arity == arity)
            .filter_map(|candidate| candidate.trait_method.as_ref())
            .filter(|id| {
                id.trait_name == owner && id.method == method && id.type_args.len() == args.len()
            })
            .filter(|id| {
                args.iter().zip(&id.type_args).all(|(left, right)| {
                    unify(left, right, &[], &mut HashMap::new()).is_ok()
                        && unify(right, left, &[], &mut HashMap::new()).is_ok()
                })
            });
        let identity = identities.next()?;
        identities
            .next()
            .is_none()
            .then(|| identity.dispatch_owner())
    }
}
