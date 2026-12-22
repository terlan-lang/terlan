//! Inlines identity record constructors without changing argument evaluation order.

use super::super::application::record_forwarders::RecordForwarder;
use crate::terlan_typeck::{CoreExpr, CoreFunction, CoreType};
use std::collections::HashMap;

impl super::CallableTemplates {
    pub(super) fn inline_forwarder(
        &self,
        template: &CoreFunction,
        args: &[CoreExpr],
        substitution: &HashMap<String, CoreType>,
    ) -> Option<CoreExpr> {
        if self.preserve_calls || args.len() != template.params.len() {
            return None;
        }
        let forwarder = RecordForwarder::recognize(template)?;
        Some(forwarder.instantiate(args.iter().cloned(), |result| {
            super::substitute(result, &template.generic_parameter_names(), substitution)
        }))
    }
}
