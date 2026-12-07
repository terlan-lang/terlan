//! Admission policy for expressions evaluated before a VM suspension.

use super::*;

pub(super) fn require_eager_expression(
    value: &CoreExpr,
    suspending_functions: &HashSet<(String, usize)>,
    context: &str,
) -> Result<(), String> {
    if expr_calls_suspending(value, suspending_functions) || contains_process_yield(value) {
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
    region.prefix.iter().all(|binding| {
        !expr_calls_suspending(&binding.value, suspending_functions)
            && !contains_process_yield(&binding.value)
    }) && region.arguments.iter().all(|argument| {
        !expr_calls_suspending(argument, suspending_functions) && !contains_process_yield(argument)
    })
}
