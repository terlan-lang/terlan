//! Residual union types after exhaustive, unguarded list patterns.

use super::{CorePattern, CoreType, NativeConstructorLayouts, NativeExpr, NativeType, PatternPlan};

#[derive(Default)]
pub(super) struct ListCoverage {
    empty: bool,
    nonempty: bool,
}

#[cfg(test)]
#[path = "list_coverage_test.rs"]
mod tests;

impl ListCoverage {
    pub(super) fn record(&mut self, pattern: &CorePattern, guarded: bool) {
        if guarded {
            return;
        }
        self.empty |= matches!(pattern, CorePattern::List(items) if items.is_empty());
        self.nonempty |= matches!(pattern, CorePattern::ListCons { head, tail }
            if matches!(head.as_ref(), CorePattern::Var(_) | CorePattern::Wildcard)
                && matches!(tail.as_ref(), CorePattern::Var(_) | CorePattern::Wildcard));
    }

    /// Exhausting the list alternative narrows the next binding. A boxed
    /// subject must be projected before any branch or continuation reads it.
    pub(super) fn plan(
        &self,
        pattern: &CorePattern,
        value: &NativeExpr,
        value_type: NativeType,
        core: Option<&CoreType>,
        constructors: &NativeConstructorLayouts,
    ) -> Result<PatternPlan, String> {
        let residual = self.residual(pattern, core);
        if let (Some(union), Some(remaining)) = (core, residual.as_ref()) {
            if super::super::union_values::is_boxed(union) {
                let members = match remaining {
                    CoreType::Union(items) => items.iter().collect(),
                    only => vec![only],
                };
                return super::boxed::project_members(
                    pattern,
                    value,
                    value_type,
                    union,
                    &members,
                    constructors,
                    0,
                );
            }
        }
        let ty = residual
            .as_ref()
            .and_then(NativeType::from_core)
            .unwrap_or(value_type);
        super::pattern_plan(
            pattern,
            value.clone(),
            ty,
            residual.as_ref().or(core),
            constructors,
            0,
        )
    }

    pub(super) fn residual(
        &self,
        pattern: &CorePattern,
        core_type: Option<&CoreType>,
    ) -> Option<CoreType> {
        if !self.empty
            || !self.nonempty
            || !matches!(pattern, CorePattern::Var(_) | CorePattern::Wildcard)
        {
            return None;
        }
        let CoreType::Union(variants) = core_type? else {
            return None;
        };
        let remaining = variants
            .iter()
            .filter(|variant| {
                !matches!(variant, CoreType::List(_))
                    && !matches!(variant, CoreType::Apply { constructor, args }
                    if crate::compiler::native_ir::standard_abi::list(constructor) && args.len() == 1)
            })
            .cloned()
            .collect::<Vec<_>>();
        match remaining.as_slice() {
            [only] => Some(only.clone()),
            [] => None,
            _ => Some(CoreType::Union(remaining)),
        }
    }
}
