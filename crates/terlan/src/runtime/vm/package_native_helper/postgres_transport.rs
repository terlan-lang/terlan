//! Database policy over the shared actor-scoped resource transport.
use super::{postgres, resource_transport};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use crate::runtime::vm::pure_native::{PureNativeCapabilityWait, PureNativeSuspension};

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
/// VM execution state retained while a database worker runs.
pub(super) struct Continuation {
    pub(super) suspension: PureNativeSuspension,
    pub(super) wait: PureNativeCapabilityWait,
}
pub(super) type Pending<T> = resource_transport::Pending<T, postgres::Projection>;
pub(super) type Workers<T> = resource_transport::Workers<T, postgres::Projection>;

/// Allow one query and fifteen field reads on average per resource slot.
/// Calls share a finite actor budget, including failed operations. Wide rows
/// may use more calls without changing the independent handle allocation cap.
const REQUEST_LIMIT: u64 = crate::terlan_native::postgres::WORKER_RESOURCE_LIMIT as u64 * 16;

impl<T> Default for Workers<T> {
    fn default() -> Self {
        Self::new(resource_transport::Policy {
            request_limit: Some(REQUEST_LIMIT),
            request_use: |operation| match operation {
                "runtime.postgres.begin" => resource_transport::RequestUse::Open,
                "runtime.postgres.commit" | "runtime.postgres.rollback" => {
                    resource_transport::RequestUse::Finish
                }
                _ => resource_transport::RequestUse::Ordinary,
            },
            capability: "postgres",
            worker_class: "blocking",
            identity: "postgres",
            error_code: "postgres.indeterminate",
            capacity_error_code: "postgres.resource_limit",
            loss_context: "a database mutation may have occurred; do not retry automatically",
        })
    }
}
