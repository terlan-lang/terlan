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
