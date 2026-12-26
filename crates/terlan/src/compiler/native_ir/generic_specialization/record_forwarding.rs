//! Inline direct record construction and field reads without duplicating arguments.

use super::super::application::record_forwarders::RecordForwarder;
use crate::terlan_typeck::{CoreExpr, CoreFunction, CorePattern, CoreType};
use std::collections::HashMap;

impl super::CallableTemplates {
    pub(super) fn inline_forwarder(
        &self,
        template: &CoreFunction,
        args: &[CoreExpr],
        substitution: &HashMap<String, CoreType>,
    ) -> Option<CoreExpr> {
        if self.preserve_calls
            || template.native_operation.is_some()
            || args.len() != template.params.len()
        {
            return None;
        }
        if let [argument] = args {
            if let Some(read) = direct_field_read(template, argument) {
                return Some(read);
            }
        }
        let forwarder = RecordForwarder::recognize(template)?;
        Some(forwarder.instantiate(args.iter().cloned(), |result| {
            super::substitute(result, &template.generic_parameter_names(), substitution)
        }))
    }
}

/// A checked getter reads the same field for every instantiation. Substitute
/// the receiver once, before allocating a specialized body for the getter.
fn direct_field_read(template: &CoreFunction, argument: &CoreExpr) -> Option<CoreExpr> {
    let [clause] = template.clauses.as_slice() else {
        return None;
    };
    let [Some(CorePattern::Var(binding))] = clause.core_patterns.as_slice() else {
        return None;
    };
    if clause.guard.is_some() || binding != &template.params.first()?.name {
        return None;
    }
    match clause.body.core_expr.as_ref()? {
        CoreExpr::FieldAccess { base, field } if matches!(base.as_ref(), CoreExpr::Var(name) if name == binding) => {
            Some(CoreExpr::FieldAccess {
                base: Box::new(argument.clone()),
                field: field.clone(),
            })
        }
        CoreExpr::RecordAccess { base, name, field } if matches!(base.as_ref(), CoreExpr::Var(name) if name == binding) => {
            Some(CoreExpr::RecordAccess {
                base: Box::new(argument.clone()),
                name: name.clone(),
                field: field.clone(),
            })
        }
        _ => None,
    }
}
