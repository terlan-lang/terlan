//! Admission policy for expressions evaluated before a VM suspension.

use super::*;

pub(super) fn require_eager_expression(
    value: &CoreExpr,
    suspending_functions: &HashSet<(String, usize)>,
    context: &str,
) -> Result<(), String> {
    if may_suspend(value, suspending_functions) {
        return Err(format!(
            "error[native_ir.eager_suspension]: {context} cannot eagerly lower `{}`",
            value.contract_text()
        ));
    }
    Ok(())
}

pub(super) fn yield_region_inputs_are_eager(
    region: &YieldRegion,
    suspending_functions: &HashSet<(String, usize)>,
) -> bool {
    region
        .prefix
        .iter()
        .all(|binding| !may_suspend(&binding.value, suspending_functions))
        && region
            .arguments
            .iter()
            .all(|argument| !may_suspend(argument, suspending_functions))
}

/// A gated effect has no unconditional yield to extract. Join its Boolean
/// result once, then resume the surrounding branch with that value. Keep
/// the other operand inside the resumed expression so it can still be skipped.
pub(super) fn bind_condition(
    condition: &CoreExpr,
    params: &HashMap<String, usize>,
    resume: impl FnOnce(CoreExpr) -> CoreExpr,
) -> CoreExpr {
    use crate::terlan_typeck::{CoreLetBinding, CorePattern};
    let name = (0usize..)
        .map(|index| format!("$native_if_condition_{index}"))
        .find(|name| !params.contains_key(name))
        .expect("generated condition name space is unbounded");
    CoreExpr::Let {
        bindings: vec![CoreLetBinding {
            pattern: CorePattern::Var(name.clone()),
            value: condition.clone(),
        }],
        body: Box::new(resume(CoreExpr::Var(name))),
    }
}
