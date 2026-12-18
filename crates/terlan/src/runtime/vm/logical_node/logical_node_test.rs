//! Logical-node lifecycle and loopback transport tests.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::num::{NonZeroU16, NonZeroU64};
use std::sync::Arc;
use std::time::Duration;

use super::super::actor_directory::VmActorLifecycle;
use super::super::fixed_scheduler_control::VmFixedSchedulerControl;
use super::super::protocol_task_executor::bind_protocol_listener;
use super::super::scheduler_topology::{VmSchedulerId, VmSchedulerTopology};
use super::bootstrap::VmLogicalNodeBootstrap;
use super::lifecycle::NodeDirectory;
use super::lifecycle::{
    VmLogicalNodeEndpoint, VmLogicalNodeLifecycle, VmLogicalNodeLifecycleError, VmLogicalNodePhase,
};
use super::node_transport::{
    encode_node_transport_frame, VmNodePayloadDecoder, VmNodeTransportRouter,
    VM_NODE_MAX_FRAME_BYTES,
};

/// Builds one valid logical endpoint used by lifecycle tests.
fn endpoint(name: &str, port: u16) -> VmLogicalNodeEndpoint {
    VmLogicalNodeEndpoint::new(
        name.to_owned(),
        NonZeroU16::new(port).expect("test endpoint port"),
    )
    .expect("valid test endpoint")
}

/// Advances one logical node through every startup readiness barrier.
fn ready_node(name: &str, port: u16) -> VmLogicalNodeLifecycle {
    let mut node = VmLogicalNodeLifecycle::new(endpoint(name, port));
    node.acknowledge_scheduler_pool_ready()
        .expect("scheduler pool ready");
    node.acknowledge_listener_ready().expect("listener ready");
    node.acknowledge_transport_router_ready()
        .expect("router ready");
    node
}

/// Registration identity survives duplicate attempts and rejects stale owners.
#[test]
fn directory_preserves_the_current_registration() {
    let mut directory = NodeDirectory::default();
    let endpoint = endpoint("worker", 8081);
    let first = directory
        .register(endpoint.clone())
        .expect("first registration");
    assert_eq!(
        directory.register(endpoint.clone()),
        Err(VmLogicalNodeLifecycleError::RegistrationRejected)
    );
    directory.unregister(&first).expect("withdraw");
    let second = directory.register(endpoint.clone()).expect("new owner");
    assert_eq!(
        directory.unregister(&first),
        Err(VmLogicalNodeLifecycleError::RegistrationOwnershipLost)
    );
    assert_eq!(directory.lookup("worker"), Some(&endpoint));
    directory.unregister(&second).expect("withdraw new owner");
    assert!(directory.lookup("worker").is_none());
}

/// Proves registration cannot precede any logical-node readiness barrier.
#[test]
fn logical_node_registers_only_after_pool_listener_and_router_are_ready() {
    let mut state = NodeDirectory::default();
    let mut node = VmLogicalNodeLifecycle::new(endpoint("ready@host", 8081));
    assert!(matches!(
        node.register(&mut state),
        Err(VmLogicalNodeLifecycleError::InvalidTransition {
            phase: VmLogicalNodePhase::Created,
            operation: "register"
        })
    ));
    node.acknowledge_scheduler_pool_ready().expect("pool ready");
    node.acknowledge_listener_ready().expect("listener ready");
    node.acknowledge_transport_router_ready()
        .expect("router ready");
    node.register(&mut state).expect("register ready node");

    assert_eq!(node.phase(), VmLogicalNodePhase::Registered);
    assert_eq!(state.lookup("ready@host"), Some(node.endpoint()));
    assert_eq!(node.endpoint().transport_port(), 8081);
    assert_eq!(state.names().len(), 1);
}

/// Proves actor migration changes routing without changing local registration.
#[test]
fn one_logical_registration_survives_scheduler_owner_migration() {
    let topology = VmSchedulerTopology::new(2).expect("two schedulers");
    let actors = VmFixedSchedulerControl::<()>::default();
    let actor_id = NonZeroU64::new(2).expect("actor id");
    let route = topology.route(actor_id);
    actors.register(route).expect("register actor route");
    let mut state = NodeDirectory::default();
    let mut node = ready_node("stable@host", 8082);
    node.register(&mut state).expect("register logical node");

    assert_eq!(node.route_incoming(&actors, actor_id), Ok(route));
    let destination = topology
        .schedulers()
        .find(|scheduler| *scheduler != route.scheduler())
        .expect("migration destination");
    let ticket = actors
        .begin_migration(route, destination)
        .expect("begin actor migration");
    let migrated = actors
        .complete_migration(ticket)
        .expect("complete actor migration");

    assert_eq!(node.route_incoming(&actors, actor_id), Ok(migrated));
    assert_eq!(state.names().len(), 1);
}

/// Proves orderly shutdown closes admission before registration removal.
#[test]
fn node_shutdown_closes_admission_before_unregistering() {
    let mut state = NodeDirectory::default();
    let mut node = ready_node("shutdown@host", 8083);
    node.register(&mut state).expect("register logical node");
    assert!(node.admits_transport());
    assert!(matches!(
        node.unregister(&mut state),
        Err(VmLogicalNodeLifecycleError::InvalidTransition {
            phase: VmLogicalNodePhase::Registered,
            operation: "unregister"
        })
    ));

    node.close_admission().expect("close admission");
    assert!(!node.admits_transport());
    node.unregister(&mut state).expect("unregister node");
    node.acknowledge_stopped().expect("stop node");
    assert_eq!(node.phase(), VmLogicalNodePhase::Stopped);
    assert_eq!(state.names().len(), 0);
}

/// Proves fail-stop cleanup does not depend on a scheduler owner response.
#[test]
fn fail_stop_unregisters_without_scheduler_cooperation() {
    let mut state = NodeDirectory::default();
    let mut node = ready_node("failed@host", 8084);
    node.register(&mut state).expect("register logical node");

    node.fail_stop(&mut state).expect("fail-stop logical node");

    assert_eq!(node.phase(), VmLogicalNodePhase::Stopped);
    assert_eq!(state.names().len(), 0);
}

/// Invalid endpoint names must never enter a directory.
#[test]
fn endpoint_validation_fails_closed() {
    for name in [String::new(), "a\0b".to_string(), "λ".repeat(256)] {
        assert_eq!(
            VmLogicalNodeEndpoint::new(name, NonZeroU16::MIN),
            Err(VmLogicalNodeLifecycleError::InvalidNodeName)
        );
    }
    assert!(VmLogicalNodeEndpoint::new("λ".repeat(255), NonZeroU16::MIN).is_ok());
}

/// Proves node routing publishes only through the actor's current owner entry.
#[test]
fn logical_node_router_publishes_to_current_actor_owner() {
    let topology = VmSchedulerTopology::new(2).expect("topology");
    let actors = Arc::new(VmFixedSchedulerControl::<Vec<u8>>::default());
    let actor_id = NonZeroU64::new(1).expect("actor");
    let original = topology.route(actor_id);
    actors.register(original).expect("register actor");
    let decoder: VmNodePayloadDecoder<Vec<u8>> = Arc::new(|bytes| Ok(bytes.to_vec()));
    let router = VmNodeTransportRouter::new(Arc::clone(&actors), decoder);

    assert!(router.route(actor_id, b"closed").is_err());
    router.open_admission();
    assert_eq!(router.route(actor_id, b"first"), Ok(original));
    let destination = VmSchedulerId::primary()
        .index()
        .checked_add(1)
        .and_then(|index| {
            topology
                .schedulers()
                .find(|scheduler| scheduler.index() == index)
        })
        .expect("secondary scheduler");
    let migrated = actors
        .complete_migration(
            actors
                .begin_migration(original, destination)
                .expect("begin migration"),
        )
        .expect("complete migration");
    assert_eq!(router.route(actor_id, b"second"), Ok(migrated));

    let lease = actors
        .acquire(migrated, migrated.scheduler())
        .expect("acquire migrated actor");
    assert_eq!(
        actors.drain(&lease).expect("drain actor"),
        vec![b"first".to_vec(), b"second".to_vec()]
    );
    actors
        .release(lease, VmActorLifecycle::Parked)
        .expect("release actor");
    router.close_admission();
    assert!(router.route(actor_id, b"late").is_err());
}

/// Proves logical-node framing is deterministic and bounded before allocation.
#[test]
fn logical_node_transport_frame_is_bounded_and_actor_addressed() {
    let actor = NonZeroU64::new(42).expect("actor");
    let frame = encode_node_transport_frame(actor, b"payload").expect("frame");

    assert_eq!(
        u32::from_be_bytes(frame[..4].try_into().expect("length")),
        15
    );
    assert_eq!(
        u64::from_be_bytes(frame[4..12].try_into().expect("actor")),
        42
    );
    assert_eq!(&frame[12..], b"payload");
    assert!(encode_node_transport_frame(actor, &vec![0; VM_NODE_MAX_FRAME_BYTES]).is_err());
}

/// Proves bootstrap discovery, owner migration, and withdrawal.
#[test]
#[ignore = "requires loopback socket access"]
fn logical_node_bootstrap_runs_discovery_transport_and_shutdown_full_cycle() {
    let topology = VmSchedulerTopology::new(2).expect("topology");
    let state = Arc::new(std::sync::Mutex::new(NodeDirectory::default()));
    let actors = Arc::new(VmFixedSchedulerControl::<Vec<u8>>::default());
    let actor_id = NonZeroU64::new(1).expect("actor");
    let original = topology.route(actor_id);
    actors.register(original).expect("register actor");
    let listener = bind_protocol_listener("127.0.0.1", 0).expect("node listener");
    let decoder: VmNodePayloadDecoder<Vec<u8>> = Arc::new(|bytes| Ok(bytes.to_vec()));
    let mut node = VmLogicalNodeBootstrap::start(
        listener,
        "worker".to_owned(),
        topology.clone(),
        Arc::clone(&actors),
        decoder,
        Arc::clone(&state),
    )
    .expect("start logical node");

    assert_eq!(node.phase(), VmLogicalNodePhase::Registered);
    assert!(node.admits_transport());
    assert_eq!(
        state
            .lock()
            .expect("directory")
            .lookup("worker")
            .map(VmLogicalNodeEndpoint::transport_port),
        Some(node.transport_addr().port())
    );
    assert_eq!(
        send_node_message(node.transport_addr(), actor_id, b"first"),
        vec![0, 0, 0, 0, 0]
    );
    let destination = topology
        .schedulers()
        .find(|scheduler| *scheduler != original.scheduler())
        .expect("migration destination");
    let migrated = actors
        .complete_migration(
            actors
                .begin_migration(original, destination)
                .expect("begin migration"),
        )
        .expect("complete migration");
    assert_eq!(
        send_node_message(node.transport_addr(), actor_id, b"second"),
        vec![0, 0, 0, 0, 1]
    );
    let lease = actors
        .acquire(migrated, migrated.scheduler())
        .expect("acquire actor");
    assert_eq!(
        actors.drain(&lease).expect("drain messages"),
        vec![b"first".to_vec(), b"second".to_vec()]
    );
    actors
        .release(lease, VmActorLifecycle::Parked)
        .expect("release actor");

    node.stop().expect("stop logical node");
    assert_eq!(node.phase(), VmLogicalNodePhase::Stopped);
    assert!(state.lock().expect("directory").lookup("worker").is_none());
}

/// Sends one actor-addressed payload and returns its terminal acknowledgement.
fn send_node_message(address: std::net::SocketAddr, actor: NonZeroU64, payload: &[u8]) -> Vec<u8> {
    let mut stream = connect(address);
    stream
        .write_all(&encode_node_transport_frame(actor, payload).expect("node frame"))
        .expect("write node frame");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).expect("read node ack");
    response
}

/// Opens one bounded loopback test connection.
fn connect(address: std::net::SocketAddr) -> TcpStream {
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .expect("connect loopback service");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    stream
}
