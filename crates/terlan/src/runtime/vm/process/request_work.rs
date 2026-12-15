//! Invocation lifetime identity, separate from copyable request metadata.

use super::{VmProcessId, VmProcessState, VmProcessTable};
use crate::service_foundation::RequestWorkScope;

impl VmProcessTable {
    pub(crate) fn cancelled_request_work_members(&self) -> Vec<VmProcessId> {
        self.processes
            .iter()
            .filter_map(|(pid, process)| {
                (process
                    .request_work
                    .as_ref()
                    .is_some_and(RequestWorkScope::cancelled)
                    && !matches!(process.state, VmProcessState::Exited(_)))
                .then_some(pid)
            })
            .collect()
    }
    /// Marks the exact invocation scope before returning its local live owners.
    /// Actors transferred elsewhere retain the same cancellation observation.
    pub(crate) fn cancel_request_work(
        &self,
        owner: VmProcessId,
    ) -> Result<Vec<VmProcessId>, String> {
        let process = self
            .get(owner)
            .ok_or_else(|| format!("missing process {}", owner.as_u64()))?;
        let Some(scope) = &process.request_work else {
            return Ok(vec![owner]);
        };
        scope.cancel();
        Ok(self
            .processes
            .iter()
            .filter_map(|(pid, process)| {
                (process.request_work.as_ref() == Some(scope)
                    && (pid == owner || !matches!(process.state, VmProcessState::Exited(_))))
                .then_some(pid)
            })
            .collect())
    }

    pub(crate) fn request_work_members(&self, scope: &RequestWorkScope) -> Vec<VmProcessId> {
        self.processes
            .iter()
            .filter_map(|(pid, process)| {
                (process.request_work.as_ref() == Some(scope)
                    && !matches!(process.state, VmProcessState::Exited(_)))
                .then_some(pid)
            })
            .collect()
    }
}
