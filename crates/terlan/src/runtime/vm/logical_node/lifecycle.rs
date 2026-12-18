//! Supervisor-owned lifecycle for one discoverable logical VM node.

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU16;
use std::num::NonZeroU64;
use std::sync::Arc;

use super::super::fixed_scheduler_control::VmFixedSchedulerControl;
use super::super::scheduler_topology::VmFixedActorRoute;

/// One bound node listener in the local test topology.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct VmLogicalNodeEndpoint {
    name: String,
    transport_port: NonZeroU16,
}

impl VmLogicalNodeEndpoint {
    /// Rejects invalid or oversized names before making them discoverable.
    pub(crate) fn new(
        name: String,
        transport_port: NonZeroU16,
    ) -> Result<Self, VmLogicalNodeLifecycleError> {
        if name.is_empty() || name.contains('\0') || name.chars().count() > 255 {
            return Err(VmLogicalNodeLifecycleError::InvalidNodeName);
        }
        Ok(Self {
            name,
            transport_port,
        })
    }

    /// Returns the logical node transport port.
    pub(crate) const fn transport_port(&self) -> u16 {
        self.transport_port.get()
    }
}

/// One local directory per test topology. Each registration has its own identity.
#[derive(Default)]
pub(crate) struct NodeDirectory(BTreeMap<String, Arc<VmLogicalNodeEndpoint>>);

impl NodeDirectory {
    /// Publishes an endpoint once and returns the exact registration needed for removal.
    pub(crate) fn register(
        &mut self,
        endpoint: VmLogicalNodeEndpoint,
    ) -> Result<Arc<VmLogicalNodeEndpoint>, VmLogicalNodeLifecycleError> {
        let std::collections::btree_map::Entry::Vacant(slot) = self.0.entry(endpoint.name.clone())
        else {
            return Err(VmLogicalNodeLifecycleError::RegistrationRejected);
        };
        Ok(Arc::clone(slot.insert(Arc::new(endpoint))))
    }

    /// Resolves the listener currently registered under this name.
    pub(crate) fn lookup(&self, name: &str) -> Option<&VmLogicalNodeEndpoint> {
        self.0.get(name).map(Arc::as_ref)
    }

    /// Lists the names of all active listeners.
    pub(crate) fn names(&self) -> impl ExactSizeIterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// A stale supervisor cannot withdraw a new listener with the same name.
    pub(crate) fn unregister(
        &mut self,
        registration: &Arc<VmLogicalNodeEndpoint>,
    ) -> Result<(), VmLogicalNodeLifecycleError> {
        if !self
            .0
            .get(&registration.name)
            .is_some_and(|active| Arc::ptr_eq(active, registration))
        {
            return Err(VmLogicalNodeLifecycleError::RegistrationOwnershipLost);
        }
        self.0.remove(&registration.name);
        Ok(())
    }
}

/// Observable startup and shutdown phase for one logical node.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VmLogicalNodePhase {
    /// No runtime component has reported readiness.
    Created,
    /// Every configured scheduler owner is ready.
    SchedulerPoolReady,
    /// The node transport listener is bound and accepting readiness events.
    ListenerReady,
    /// The transport router can resolve current actor owners.
    RouterReady,
    /// One local registration owns the logical endpoint.
    Registered,
    /// New node transport admission is closed while accepted work drains.
    AdmissionClosed,
    /// The local registration has been removed.
    Unregistered,
    /// All node-owned runtime components have stopped.
    Stopped,
}

/// Typed rejection from the logical-node lifecycle state machine.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum VmLogicalNodeLifecycleError {
    /// The endpoint node name violates local constraints.
    InvalidNodeName,
    /// An operation was attempted outside its required lifecycle phase.
    InvalidTransition {
        /// Phase observed before the rejected operation.
        phase: VmLogicalNodePhase,
        /// Stable operation name.
        operation: &'static str,
    },
    /// The directory rejected the logical endpoint registration.
    RegistrationRejected,
    /// The registration disappeared or belongs to another supervisor.
    RegistrationOwnershipLost,
    /// Incoming node work could not resolve a live actor owner.
    TransportRoute(String),
}

impl fmt::Display for VmLogicalNodeLifecycleError {
    /// Renders a stable lifecycle diagnostic.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidNodeName => formatter.write_str("invalid local node name"),
            Self::InvalidTransition { phase, operation } => {
                write!(
                    formatter,
                    "operation `{operation}` is invalid during {phase:?}"
                )
            }
            Self::RegistrationRejected => formatter.write_str("local registration was rejected"),
            Self::RegistrationOwnershipLost => {
                formatter.write_str("local registration ownership was lost")
            }
            Self::TransportRoute(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for VmLogicalNodeLifecycleError {}

/// Supervisor-owned readiness, registration, admission, and shutdown state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct VmLogicalNodeLifecycle {
    endpoint: VmLogicalNodeEndpoint,
    phase: VmLogicalNodePhase,
    registration: Option<Arc<VmLogicalNodeEndpoint>>,
}

impl VmLogicalNodeLifecycle {
    /// Creates one dormant logical node under its shard supervisor.
    pub(crate) fn new(endpoint: VmLogicalNodeEndpoint) -> Self {
        Self {
            endpoint,
            phase: VmLogicalNodePhase::Created,
            registration: None,
        }
    }

    /// Returns the current logical-node lifecycle phase.
    pub(crate) const fn phase(&self) -> VmLogicalNodePhase {
        self.phase
    }

    /// Returns the endpoint owned by this logical node.
    pub(crate) const fn endpoint(&self) -> &VmLogicalNodeEndpoint {
        &self.endpoint
    }

    /// Records readiness of the complete scheduler pool, not one scheduler.
    pub(crate) fn acknowledge_scheduler_pool_ready(
        &mut self,
    ) -> Result<(), VmLogicalNodeLifecycleError> {
        self.advance(
            VmLogicalNodePhase::Created,
            VmLogicalNodePhase::SchedulerPoolReady,
            "acknowledge_scheduler_pool_ready",
        )
    }

    /// Records that the logical node listener is bound and ready.
    pub(crate) fn acknowledge_listener_ready(&mut self) -> Result<(), VmLogicalNodeLifecycleError> {
        self.advance(
            VmLogicalNodePhase::SchedulerPoolReady,
            VmLogicalNodePhase::ListenerReady,
            "acknowledge_listener_ready",
        )
    }

    /// Records that incoming node work can resolve current actor owners.
    pub(crate) fn acknowledge_transport_router_ready(
        &mut self,
    ) -> Result<(), VmLogicalNodeLifecycleError> {
        self.advance(
            VmLogicalNodePhase::ListenerReady,
            VmLogicalNodePhase::RouterReady,
            "acknowledge_transport_router_ready",
        )
    }

    /// Publishes exactly one ready logical endpoint.
    pub(crate) fn register(
        &mut self,
        directory: &mut NodeDirectory,
    ) -> Result<(), VmLogicalNodeLifecycleError> {
        self.require_phase(VmLogicalNodePhase::RouterReady, "register")?;
        self.registration = Some(directory.register(self.endpoint.clone())?);
        self.phase = VmLogicalNodePhase::Registered;
        Ok(())
    }

    /// Returns whether incoming node transport admission is open.
    pub(crate) const fn admits_transport(&self) -> bool {
        matches!(self.phase, VmLogicalNodePhase::Registered)
    }

    /// Routes incoming node work to the actor's current scheduler owner.
    pub(crate) fn route_incoming<P>(
        &self,
        actors: &VmFixedSchedulerControl<P>,
        actor_id: NonZeroU64,
    ) -> Result<VmFixedActorRoute, VmLogicalNodeLifecycleError> {
        if !self.admits_transport() {
            return Err(VmLogicalNodeLifecycleError::InvalidTransition {
                phase: self.phase,
                operation: "route_incoming",
            });
        }
        actors
            .resolve_route(actor_id)
            .map_err(VmLogicalNodeLifecycleError::TransportRoute)
    }

    /// Stops new node transport admission before registration removal.
    pub(crate) fn close_admission(&mut self) -> Result<(), VmLogicalNodeLifecycleError> {
        self.advance(
            VmLogicalNodePhase::Registered,
            VmLogicalNodePhase::AdmissionClosed,
            "close_admission",
        )
    }

    /// Removes the exact registration after admission has stopped.
    pub(crate) fn unregister(
        &mut self,
        directory: &mut NodeDirectory,
    ) -> Result<(), VmLogicalNodeLifecycleError> {
        self.require_phase(VmLogicalNodePhase::AdmissionClosed, "unregister")?;
        directory.unregister(
            self.registration
                .as_ref()
                .ok_or(VmLogicalNodeLifecycleError::RegistrationOwnershipLost)?,
        )?;
        self.registration = None;
        self.phase = VmLogicalNodePhase::Unregistered;
        Ok(())
    }

    /// Marks node-owned components stopped after registration removal.
    pub(crate) fn acknowledge_stopped(&mut self) -> Result<(), VmLogicalNodeLifecycleError> {
        self.advance(
            VmLogicalNodePhase::Unregistered,
            VmLogicalNodePhase::Stopped,
            "acknowledge_stopped",
        )
    }

    /// Executes fail-stop ordering without depending on scheduler availability.
    pub(crate) fn fail_stop(
        &mut self,
        directory: &mut NodeDirectory,
    ) -> Result<(), VmLogicalNodeLifecycleError> {
        self.close_admission()?;
        self.unregister(directory)?;
        self.acknowledge_stopped()
    }

    /// Advances one exact phase transition.
    fn advance(
        &mut self,
        expected: VmLogicalNodePhase,
        next: VmLogicalNodePhase,
        operation: &'static str,
    ) -> Result<(), VmLogicalNodeLifecycleError> {
        self.require_phase(expected, operation)?;
        self.phase = next;
        Ok(())
    }

    /// Rejects an operation unless the exact expected phase is active.
    fn require_phase(
        &self,
        expected: VmLogicalNodePhase,
        operation: &'static str,
    ) -> Result<(), VmLogicalNodeLifecycleError> {
        if self.phase == expected {
            return Ok(());
        }
        Err(VmLogicalNodeLifecycleError::InvalidTransition {
            phase: self.phase,
            operation,
        })
    }
}
