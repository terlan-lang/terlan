use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize};

pub(crate) fn with_protocol_scheduler_for_test<R>(
    scheduler: VmSchedulerId,
    operation: impl FnOnce() -> R,
) -> R {
    struct ProtocolSchedulerReset(Option<VmSchedulerId>);
    impl Drop for ProtocolSchedulerReset {
        fn drop(&mut self) {
            CURRENT_PROTOCOL_SCHEDULER.with(|current| current.set(self.0));
        }
    }

    let prior = CURRENT_PROTOCOL_SCHEDULER.with(|current| current.replace(Some(scheduler)));
    let _reset = ProtocolSchedulerReset(prior);
    operation()
}

/// Runs one test operation under an exact protocol connection owner.
pub(crate) fn with_protocol_task_for_test<R>(
    route: VmProtocolTaskRoute,
    operation: impl FnOnce() -> R,
) -> R {
    with_protocol_scheduler_for_test(route.scheduler(), || with_protocol_task(route, operation))
}

#[test]
fn draining_closes_listener_and_repolls_idle_connections_before_join() {
    use std::time::{Duration, Instant};
    let (ready, admitted) = mpsc::channel();
    let finishing = Arc::new(AtomicBool::new(false));
    let finish = Arc::clone(&finishing);
    let factory: VmProtocolTaskFactory = Arc::new(move |stream, _| {
        let finish = Arc::clone(&finish);
        let mut ready = Some(ready.clone());
        Box::pin(std::future::poll_fn(move |_| {
            let _transport = &stream;
            if let Some(tx) = ready.take() {
                tx.send(()).unwrap();
                return TaskPoll::Pending;
            }
            if finish.load(Ordering::Acquire) {
                TaskPoll::Ready(Ok(()))
            } else {
                TaskPoll::Pending
            }
        }))
    });
    let mut server = start_protocol_tasks_with_topology(
        std_net::TcpListener::bind("127.0.0.1:0").unwrap(),
        factory,
        VmSchedulerTopology::new(2).unwrap(),
    )
    .unwrap();
    let address = server.local_addr();
    let _clients = (0..4)
        .map(|_| std_net::TcpStream::connect(address).unwrap())
        .collect::<Vec<_>>();
    for _ in 0..4 {
        admitted.recv_timeout(Duration::from_secs(3)).unwrap();
    }
    assert!(!server.drained());
    finishing.store(true, Ordering::Release);
    server.begin_drain();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !server.drained() {
        assert!(Instant::now() < deadline, "idle connections must see drain");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(std_net::TcpStream::connect(address).is_err());
    server.stop().unwrap();
}

#[test]
fn protocol_routes_are_stable_and_processes_are_unique() {
    let scheduler = VmSchedulerId::primary();
    let first = next_protocol_task_route(scheduler).expect("first protocol route");
    let second = next_protocol_task_route(scheduler).expect("second protocol route");

    assert_eq!(first.scheduler, scheduler);
    assert_eq!(second.scheduler, scheduler);
    assert_ne!(first.process, second.process);
}

#[test]
fn protocol_local_resources_keep_the_hot_identity_in_a_direct_slot() {
    let mut resources = VmProtocolLocalResources::default();
    let mut initializations = 0;
    let first = resources
        .with_resource(
            41,
            || {
                initializations += 1;
                Ok::<_, String>(7_u64)
            },
            |value| {
                *value += 1;
                Ok(*value)
            },
        )
        .expect("initialize active resource");
    let second = resources
        .with_resource(
            41,
            || {
                initializations += 1;
                Ok::<_, String>(0_u64)
            },
            |value| {
                *value += 1;
                Ok(*value)
            },
        )
        .expect("reuse active resource");

    assert_eq!((first, second), (8, 9));
    assert_eq!(initializations, 1);
    assert!(resources.inactive.is_empty());
}

#[test]
fn protocol_local_resources_demote_and_retire_cold_identities() {
    let mut resources = VmProtocolLocalResources::default();
    resources
        .with_resource(10, || Ok::<_, String>("ten".to_string()), |_| Ok(()))
        .expect("first resource");
    resources
        .with_resource(20, || Ok::<_, String>(20_u64), |_| Ok(()))
        .expect("second resource");
    assert_eq!(resources.inactive.len(), 1);

    resources
        .with_resource(
            10,
            || Err::<String, _>("must reuse cold resource".to_string()),
            |value| {
                assert_eq!(value, "ten");
                Ok(())
            },
        )
        .expect("promote cold resource");
    resources.retire(10);
    assert!(resources.active.is_none());
    assert_eq!(resources.inactive.len(), 1);
    resources.retire(20);
    assert!(resources.inactive.is_empty());
}

#[test]
fn protocol_resource_cleanup_reaches_distinct_owners_with_the_same_scheduler_id() {
    const ID: u64 = 0x7fff_0000_0000_0042;
    let mut owners = Vec::new();
    for _ in 0..2 {
        let (command, commands) = mpsc::channel::<bool>();
        let (reply, replies) = mpsc::channel();
        let join = thread::spawn(move || {
            with_protocol_scheduler_for_test(VmSchedulerId::primary(), || {
                let poll = Poll::new().unwrap();
                let owner = OnceLock::new();
                owner.set(thread::current().id()).unwrap();
                let port = Arc::new(VmProtocolControlPort {
                    cleanup_requested: AtomicBool::new(false),
                    owner,
                    scheduler: VmSchedulerId::primary(),
                    messages: VmLazyBoundedQueue::bounded(64),
                    poll_waker: Arc::new(MioWaker::new(poll.registry(), TASK_WAKE_TOKEN).unwrap()),
                });
                PROTOCOL_CONTROL_PORTS
                    .get_or_init(|| Mutex::new(Vec::new()))
                    .lock()
                    .unwrap()
                    .push(Arc::downgrade(&port));
                with_current_protocol_resource_cleanup(
                    ID,
                    |_| Ok(10_usize),
                    |value| {
                        *value = 11;
                        Ok(())
                    },
                    |_| Ok(()),
                )
                .unwrap();
                with_current_protocol_resource(ID, |_| Ok("other type".to_owned()), |_| Ok(()))
                    .unwrap();
                for identity in ID + 1..ID + 65 {
                    assert!(port
                        .messages
                        .push(VmProtocolControl::RetireResource(identity))
                        .is_ok());
                }
                reply.send(0).unwrap();
                if commands.recv().unwrap() {
                    for _ in 0..128 {
                        request_protocol_resource_cleanup().unwrap();
                    }
                }
                reply.send(0).unwrap();
                commands.recv().unwrap();
                assert_eq!(
                    port.messages.len(),
                    64,
                    "cleanup does not consume queue capacity"
                );
                port.drain_cleanup().unwrap();
                assert_eq!(
                    port.messages.len(),
                    64,
                    "cleanup runs before the full queue drains"
                );
                while let Ok(command) = port.messages.pop() {
                    PROTOCOL_LOCAL_RESOURCES.with(|resources| {
                        let mut resources = resources.borrow_mut();
                        match command {
                            VmProtocolControl::RetireResource(identity) => {
                                resources.retire(identity)
                            }
                            VmProtocolControl::Shutdown => panic!("unexpected shutdown"),
                        }
                    });
                }
                let value =
                    with_existing_current_protocol_resource(ID, |value: &mut usize| Ok(*value))
                        .unwrap();
                assert_eq!(
                    with_existing_current_protocol_resource(ID, |value: &mut String| Ok(
                        value.clone()
                    ))
                    .unwrap(),
                    "other type"
                );
                reply.send(value).unwrap();
            })
        });
        owners.push((command, replies, join));
    }
    for (_, replies, _) in &owners {
        replies
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    }
    owners[0].0.send(true).unwrap();
    owners[1].0.send(false).unwrap();
    for (_, replies, _) in &owners {
        replies
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    }
    for (command, _, _) in &owners {
        command.send(false).unwrap();
    }
    for (_, replies, join) in owners {
        assert_eq!(
            replies
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap(),
            11
        );
        join.join().unwrap();
    }
}

#[test]
fn generation_tagged_task_tokens_reuse_slots_without_aliasing_stale_events() {
    let slot = 7;
    let first = Token(FIRST_TASK_TOKEN + MAX_TASKS_PER_SHARD + slot);
    let second = Token(FIRST_TASK_TOKEN + (2 * MAX_TASKS_PER_SHARD) + slot);

    assert_eq!(task_slot_for_token(first), Some(slot));
    assert_eq!(task_slot_for_token(second), Some(slot));
    assert_ne!(first, second);
    assert_eq!(task_slot_for_token(ACCEPTOR_LISTENER_TOKEN), None);
    assert_eq!(task_slot_for_token(TASK_WAKE_TOKEN), None);
}

#[test]
fn readiness_wake_preserves_vm_ownership_and_transport_state() {
    let route = next_protocol_task_route(VmSchedulerId::primary()).expect("protocol route");
    let wake = VmSocketReadinessWake {
        route,
        readable: true,
        writable: false,
        closed: true,
    };

    assert_eq!(wake.route, route);
    assert!(wake.readable);
    assert!(!wake.writable);
    assert!(wake.closed);
}

#[test]
fn protocol_completion_origin_rejects_foreign_and_ambient_threads() {
    let topology = VmSchedulerTopology::new(2).expect("topology");
    let mut schedulers = topology.schedulers();
    let primary = schedulers.next().expect("primary scheduler");
    let secondary = schedulers.next().expect("secondary scheduler");
    let route = next_protocol_task_route(secondary).expect("protocol route");

    let ambient = route
        .validate_completion_origin()
        .expect_err("ambient thread must be rejected");
    assert!(
        ambient.contains("outside a protocol scheduler"),
        "{ambient}"
    );
    let foreign = with_protocol_scheduler_for_test(primary, || route.validate_completion_origin())
        .expect_err("foreign protocol owner must be rejected");
    assert!(foreign.contains("not scheduler 0"), "{foreign}");
    with_protocol_scheduler_for_test(secondary, || route.validate_completion_origin())
        .expect("exact protocol owner");
}

#[test]
fn repeated_task_wakes_queue_one_vm_poll() {
    let poll = Poll::new().expect("poll");
    let queue = Arc::new(VmLazyBoundedQueue::bounded(4));
    let wake = Arc::new(VmProtocolTaskWake {
        token: AtomicUsize::new(FIRST_TASK_TOKEN),
        scheduled: AtomicBool::new(false),
        owner: Arc::new(VmProtocolOwnerWake {
            scheduler: VmSchedulerId::primary(),
            registry: poll.registry().try_clone().expect("registry clone"),
            queue: Arc::clone(&queue),
            poll_waker: Arc::new(
                MioWaker::new(poll.registry(), TASK_WAKE_TOKEN).expect("poll waker"),
            ),
        }),
    });

    wake.wake_by_ref();
    wake.wake_by_ref();

    assert!(wake.scheduled.load(Ordering::Acquire));
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.pop(), Ok(Token(FIRST_TASK_TOKEN)));
}

#[test]
fn lazy_protocol_queue_enforces_capacity_without_eager_array_storage() {
    let queue = VmLazyBoundedQueue::bounded(2);
    queue.push(1_u8).expect("first slot");
    queue.push(2_u8).expect("second slot");
    assert_eq!(queue.push(3_u8).expect_err("hard bound").into_inner(), 3);
    assert_eq!(queue.pop(), Ok(1));
    queue.push(3_u8).expect("released capacity");
    assert_eq!(queue.len(), 2);
}

#[test]
fn owner_local_task_wake_queues_without_signaling_the_readiness_poller() {
    let mut poll = Poll::new().expect("poll");
    let queue = Arc::new(VmLazyBoundedQueue::bounded(4));
    let scheduler = VmSchedulerId::primary();
    let wake = Arc::new(VmProtocolTaskWake {
        token: AtomicUsize::new(FIRST_TASK_TOKEN),
        scheduled: AtomicBool::new(false),
        owner: Arc::new(VmProtocolOwnerWake {
            scheduler,
            registry: poll.registry().try_clone().expect("registry clone"),
            queue: Arc::clone(&queue),
            poll_waker: Arc::new(
                MioWaker::new(poll.registry(), TASK_WAKE_TOKEN).expect("poll waker"),
            ),
        }),
    });

    with_protocol_scheduler_for_test(scheduler, || wake.wake_by_ref());

    let mut events = Events::with_capacity(1);
    poll.poll(&mut events, Some(std::time::Duration::ZERO))
        .expect("poll local wake events");
    assert!(events.is_empty());
    assert!(queue.is_empty());
    assert_eq!(pop_owner_local_scheduled(), Some(Token(FIRST_TASK_TOKEN)));
}

#[cfg(unix)]
#[test]
fn bound_listener_is_nonblocking_for_the_vm_acceptor() {
    let listener = bind_protocol_listener("127.0.0.1", 0).expect("listener");
    let error = listener
        .accept()
        .expect_err("empty listener must not block");

    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
}

#[test]
fn least_loaded_admission_rotates_ties_and_skips_full_shards() {
    let topology = VmSchedulerTopology::new(3).expect("topology");
    let mut polls = Vec::new();
    let mut ingresses = Vec::new();
    for scheduler in topology.schedulers() {
        let shard_poll = Poll::new().expect("shard poll");
        let acceptor_poll = Poll::new().expect("acceptor poll");
        let ingress = Arc::new(VmProtocolShardIngress {
            scheduler,
            sockets: VmLazyBoundedQueue::bounded(MAX_TASKS_PER_SHARD),
            load: VmProtocolShardLoad::new(0),
            owner_parked: VmProtocolOwnerParked::new(false),
            poll_waker: Arc::new(
                MioWaker::new(shard_poll.registry(), TASK_WAKE_TOKEN).expect("shard waker"),
            ),
            capacity: Arc::new(VmProtocolCapacity::default()),
        });
        polls.push((shard_poll, acceptor_poll));
        ingresses.push(ingress);
    }

    ingresses[0].load.store(2, Ordering::Release);
    ingresses[1].load.store(0, Ordering::Release);
    ingresses[2].load.store(1, Ordering::Release);
    assert_eq!(least_loaded_shard(&ingresses, 0), Some(1));

    let reserved = reserve_admission_target(&ingresses, 0, 1).expect("reserve remote owner");
    assert_eq!(reserved, 1);
    assert_eq!(ingresses[reserved].load(), 1);
    ingresses[reserved].release_reservation();

    for ingress in &ingresses {
        ingress.load.store(0, Ordering::Release);
    }
    assert_eq!(least_loaded_shard(&ingresses, 2), Some(2));

    ingresses[0].load.store(1, Ordering::Release);
    assert_eq!(least_loaded_shard(&ingresses, 2), Some(2));

    ingresses[2]
        .load
        .store(MAX_TASKS_PER_SHARD, Ordering::Release);
    assert_eq!(least_loaded_shard(&ingresses, 2), Some(1));

    for ingress in &ingresses {
        ingress.load.store(0, Ordering::Release);
    }
    assert_eq!(admission_target(&ingresses, 0, 2), Some(0));
    ingresses[0].load.store(1, Ordering::Release);
    assert_eq!(admission_target(&ingresses, 0, 2), Some(2));
    assert_eq!(admission_target(&ingresses, 0, 0), Some(1));
    ingresses[0].load.store(2, Ordering::Release);
    assert_eq!(admission_target(&ingresses, 0, 2), Some(2));
    ingresses[0]
        .load
        .store(MAX_TASKS_PER_SHARD, Ordering::Release);
    assert_eq!(admission_target(&ingresses, 0, 2), Some(2));

    ingresses[0]
        .load
        .store(MAX_TASKS_PER_SHARD, Ordering::Release);
    ingresses[1].load.store(1, Ordering::Release);
    ingresses[2].load.store(0, Ordering::Release);
    assert_eq!(sampled_loaded_shard(&ingresses, 1), Some(2));

    ingresses[1]
        .load
        .store(MAX_TASKS_PER_SHARD, Ordering::Release);
    ingresses[2]
        .load
        .store(MAX_TASKS_PER_SHARD, Ordering::Release);
    assert_eq!(sampled_loaded_shard(&ingresses, 1), None);
    drop(polls);
}

#[test]
fn remote_admission_reserves_execution_owner_without_using_acceptor() {
    let topology = VmSchedulerTopology::new(2).expect("topology");
    let mut polls = Vec::new();
    let ingresses = topology
        .schedulers()
        .map(|scheduler| {
            let poll = Poll::new().expect("shard poll");
            let ingress = Arc::new(VmProtocolShardIngress {
                scheduler,
                sockets: VmLazyBoundedQueue::bounded(MAX_TASKS_PER_SHARD),
                load: VmProtocolShardLoad::new(0),
                owner_parked: VmProtocolOwnerParked::new(false),
                poll_waker: Arc::new(
                    MioWaker::new(poll.registry(), TASK_WAKE_TOKEN).expect("shard waker"),
                ),
                capacity: Arc::new(VmProtocolCapacity::default()),
            });
            polls.push(poll);
            ingress
        })
        .collect::<Vec<_>>();

    let target = reserve_remote_admission_target(&ingresses, 0, 0).expect("remote reservation");
    assert_eq!(target, 1);
    assert_eq!(ingresses[0].load(), 0);
    assert_eq!(ingresses[1].load(), 1);
    ingresses[target].release_reservation();
}

#[test]
fn idle_acceptor_owner_reclaims_connections_from_an_active_remote_wave() {
    let topology = VmSchedulerTopology::new(2).expect("topology");
    let mut polls = Vec::new();
    let ingresses = topology
        .schedulers()
        .map(|scheduler| {
            let poll = Poll::new().expect("shard poll");
            let ingress = Arc::new(VmProtocolShardIngress {
                scheduler,
                sockets: VmLazyBoundedQueue::bounded(MAX_TASKS_PER_SHARD),
                load: VmProtocolShardLoad::new(0),
                owner_parked: VmProtocolOwnerParked::new(false),
                poll_waker: Arc::new(
                    MioWaker::new(poll.registry(), TASK_WAKE_TOKEN).expect("shard waker"),
                ),
                capacity: Arc::new(VmProtocolCapacity::default()),
            });
            polls.push(poll);
            ingress
        })
        .collect::<Vec<_>>();
    ingresses[1].load.store(1, Ordering::Release);

    let target = reserve_admission_target(&ingresses, 0, 0).expect("local reservation");
    assert_eq!(target, 0);
    assert_eq!(ingresses[0].load(), 1);
    assert_eq!(ingresses[1].load(), 1);
    ingresses[target].release_reservation();
}

#[test]
fn task_completion_wakes_only_a_capacity_blocked_acceptor() {
    let shard_poll = Poll::new().expect("shard poll");
    let mut acceptor_poll = Poll::new().expect("acceptor poll");
    let capacity = Arc::new(VmProtocolCapacity::default());
    let capacity_waker = Arc::new(
        MioWaker::new(acceptor_poll.registry(), ACCEPTOR_CAPACITY_TOKEN).expect("acceptor waker"),
    );
    capacity.register(&capacity_waker).expect("register waker");
    let ingress = VmProtocolShardIngress {
        scheduler: VmSchedulerId::primary(),
        sockets: VmLazyBoundedQueue::bounded(MAX_TASKS_PER_SHARD),
        load: VmProtocolShardLoad::new(1),
        owner_parked: VmProtocolOwnerParked::new(false),
        poll_waker: Arc::new(
            MioWaker::new(shard_poll.registry(), TASK_WAKE_TOKEN).expect("shard waker"),
        ),
        capacity: Arc::clone(&capacity),
    };
    let mut events = Events::with_capacity(2);

    ingress.complete();
    acceptor_poll
        .poll(&mut events, Some(std::time::Duration::ZERO))
        .expect("idle acceptor poll");
    assert!(events.is_empty());

    ingress.load.store(1, Ordering::Release);
    capacity.waiting.store(true, Ordering::Release);
    ingress.complete();
    acceptor_poll
        .poll(&mut events, Some(std::time::Duration::from_secs(1)))
        .expect("capacity acceptor poll");
    assert!(events
        .iter()
        .any(|event| event.token() == ACCEPTOR_CAPACITY_TOKEN));
    assert!(!capacity.waiting.load(Ordering::Acquire));
}

#[test]
fn remote_ingress_publishes_before_waking_a_parked_owner() {
    let mut shard_poll = Poll::new().expect("shard poll");
    let ingress = VmProtocolShardIngress {
        scheduler: VmSchedulerId::primary(),
        sockets: VmLazyBoundedQueue::bounded(MAX_TASKS_PER_SHARD),
        load: VmProtocolShardLoad::new(0),
        owner_parked: VmProtocolOwnerParked::new(true),
        poll_waker: Arc::new(
            MioWaker::new(shard_poll.registry(), TASK_WAKE_TOKEN).expect("shard waker"),
        ),
        capacity: Arc::new(VmProtocolCapacity::default()),
    };
    let listener = std_net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
    let client = std_net::TcpStream::connect(listener.local_addr().expect("address"))
        .expect("client connection");
    let (server, _) = listener.accept().expect("server connection");

    ingress
        .admit(
            Box::new(terlan_net_native::tcp::TcpConnection::new(server).unwrap()),
            true,
        )
        .expect("remote admission");

    let mut events = Events::with_capacity(1);
    shard_poll
        .poll(&mut events, Some(std::time::Duration::from_secs(1)))
        .expect("parked owner wake");
    assert_eq!(ingress.sockets.len(), 1);
    assert_eq!(ingress.load(), 1);
    assert!(events.iter().any(|event| event.token() == TASK_WAKE_TOKEN));
    drop(client);
}

#[test]
fn cleanup_signal_survives_reentrant_resource_access_and_retirement() {
    with_protocol_scheduler_for_test(VmSchedulerId::primary(), || {
        let poll = Poll::new().unwrap();
        let owner = OnceLock::new();
        owner.set(thread::current().id()).unwrap();
        let port = Arc::new(VmProtocolControlPort {
            owner,
            scheduler: VmSchedulerId::primary(),
            cleanup_requested: AtomicBool::new(false),
            messages: VmLazyBoundedQueue::bounded(1),
            poll_waker: Arc::new(MioWaker::new(poll.registry(), TASK_WAKE_TOKEN).unwrap()),
        });
        PROTOCOL_CONTROL_PORTS
            .get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .unwrap()
            .push(Arc::downgrade(&port));
        with_current_protocol_resource_cleanup(
            909,
            |_| Ok(false),
            |cleaned| {
                *cleaned = true;
                Ok(())
            },
            |_| Ok(()),
        )
        .unwrap();
        PROTOCOL_LOCAL_RESOURCES.with(|resources| {
            let _borrow = resources.borrow_mut();
            request_protocol_resource_cleanup().unwrap();
            assert!(port.cleanup_requested.load(Ordering::Acquire));
            port.drain_cleanup().unwrap();
            assert!(port.cleanup_requested.load(Ordering::Acquire));
        });
        port.drain_cleanup().unwrap();
        assert!(
            with_existing_current_protocol_resource(909, |cleaned: &mut bool| Ok(*cleaned))
                .unwrap()
        );
        PROTOCOL_LOCAL_RESOURCES.with(|resources| resources.borrow_mut().retire(909));
        port.cleanup_requested.store(true, Ordering::Release);
        port.drain_cleanup().unwrap();
        assert!(with_existing_current_protocol_resource(909, |_: &mut bool| Ok(())).is_err());
    });
}

#[test]
fn cleanup_notification_during_sweep_is_not_lost() {
    with_protocol_scheduler_for_test(VmSchedulerId::primary(), || {
        let poll = Poll::new().unwrap();
        let port = Arc::new(VmProtocolControlPort {
            owner: OnceLock::new(),
            scheduler: VmSchedulerId::primary(),
            cleanup_requested: AtomicBool::new(true),
            messages: VmLazyBoundedQueue::bounded(1),
            poll_waker: Arc::new(MioWaker::new(poll.registry(), TASK_WAKE_TOKEN).unwrap()),
        });
        with_current_protocol_resource_cleanup(
            910,
            |_| Ok((port.clone(), 0_usize)),
            |(port, calls)| {
                *calls += 1;
                if *calls == 1 {
                    port.cleanup_requested.store(true, Ordering::Release);
                }
                Ok(())
            },
            |_| Ok(()),
        )
        .unwrap();
        port.drain_cleanup().unwrap();
        assert!(
            port.has_pending(),
            "notification after clearing the flag must survive the sweep"
        );
        port.drain_cleanup().unwrap();
        assert!(!port.has_pending());
        assert_eq!(
            with_existing_current_protocol_resource(
                910,
                |resource: &mut (Arc<VmProtocolControlPort>, usize)| Ok(resource.1)
            )
            .unwrap(),
            2
        );
        PROTOCOL_LOCAL_RESOURCES.with(|resources| resources.borrow_mut().retire(910));
    });
}
