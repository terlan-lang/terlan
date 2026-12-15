//! Bounded non-socket futures admitted to the existing protocol owner.

use super::*;
use std::collections::VecDeque;

thread_local! {
    static ADMISSION: RefCell<Option<Admission>> = const { RefCell::new(None) };
}

struct Admission {
    ingress: Arc<VmProtocolShardIngress>,
    identities: VmProtocolProcessIds,
    pending: VecDeque<PendingTask>,
}

struct PendingTask {
    route: VmProtocolTaskRoute,
    future: Option<VmProtocolTaskFuture>,
    reservation: Option<Arc<VmProtocolShardIngress>>,
}

impl Drop for PendingTask {
    fn drop(&mut self) {
        with_protocol_task(self.route, || drop(self.future.take()));
        if let Some(ingress) = self.reservation.take() {
            ingress.complete();
        }
    }
}

pub(super) struct OwnerTaskAdmission;

pub(crate) fn protocol_owner_task_admission_active() -> bool {
    ADMISSION.with(|state| state.borrow().is_some())
}

impl OwnerTaskAdmission {
    pub(super) fn enter(ingress: Arc<VmProtocolShardIngress>) -> Result<Self, String> {
        let identities = VmProtocolProcessIds::new()?;
        ADMISSION.with(|state| {
            let mut state = state.borrow_mut();
            if state.is_some() {
                return Err("error[vm.protocol_task]: owner admission already installed".into());
            }
            *state = Some(Admission {
                ingress,
                identities,
                pending: VecDeque::new(),
            });
            Ok(Self)
        })
    }
}

impl Drop for OwnerTaskAdmission {
    fn drop(&mut self) {
        // Close admission before destructors can attempt to submit more work.
        let state = ADMISSION.with(|state| state.borrow_mut().take());
        drop(state);
    }
}

/// Admits an independent future without creating a thread or another executor.
/// The factory runs only after a task slot has been reserved.
pub(crate) fn spawn_protocol_owner_task(
    factory: impl FnOnce(VmProtocolTaskRoute) -> VmProtocolTaskFuture,
) -> Result<(), String> {
    let (route, ingress) = ADMISSION.with(|state| {
        let mut state = state.borrow_mut();
        let state = state.as_mut().ok_or_else(|| {
            "error[vm.protocol_task]: no active protocol owner admission".to_string()
        })?;
        let route = state.identities.next_route(state.ingress.scheduler)?;
        if !state.ingress.try_reserve() {
            return Err("error[vm.protocol_capacity]: owner task capacity exhausted".to_string());
        }
        Ok((route, Arc::clone(&state.ingress)))
    })?;
    let mut pending = PendingTask {
        route,
        future: None,
        reservation: Some(ingress),
    };
    pending.future = Some(with_protocol_task(route, || factory(route)));
    ADMISSION.with(|state| {
        let mut state = state.borrow_mut();
        let state = state.as_mut().ok_or_else(|| {
            "error[vm.protocol_task]: protocol owner admission closed".to_string()
        })?;
        state.pending.push_back(pending);
        Ok(())
    })
}

impl VmProtocolTaskShard {
    pub(super) fn drain_owner_tasks(&mut self) {
        loop {
            let pending = ADMISSION.with(|state| {
                state
                    .borrow_mut()
                    .as_mut()
                    .and_then(|state| state.pending.pop_front())
            });
            let Some(mut pending) = pending else {
                return;
            };
            let (slot, token) = match self.vacant_task_slot() {
                Ok(slot) => slot,
                Err(error) => {
                    eprintln!("{error}");
                    continue;
                }
            };
            self.prepare_task_wake_slot(slot, token);
            self.tasks[slot] = Some(VmProtocolTask {
                token,
                route: pending.route,
                future: pending.future.take().expect("admitted owner future"),
            });
            // The task table now owns the reservation and releases it on completion.
            pending.reservation.take();
            self.active_task_count += 1;
            self.task_wake_slots[slot].waker.wake_by_ref();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    struct DropProbe {
        route: VmProtocolTaskRoute,
        dropped: Rc<Cell<bool>>,
    }

    impl Drop for DropProbe {
        fn drop(&mut self) {
            assert_eq!(current_protocol_task_route(), Some(self.route));
            assert!(!protocol_owner_task_admission_active());
            assert!(spawn_protocol_owner_task(|_| panic!("closed factory")).is_err());
            self.dropped.set(true);
        }
    }

    #[test]
    fn owner_task_admission_shares_capacity_and_cancels_unpolled_futures() {
        with_protocol_scheduler_for_test(VmSchedulerId::primary(), || {
            let startup = VmProtocolShardStartup::new(
                VmSchedulerId::primary(),
                Arc::new(|_, _| Box::pin(async { Ok(()) })),
                Arc::new(VmProtocolCapacity::default()),
            )
            .unwrap();
            let ingress = startup.ingress();
            let admission = OwnerTaskAdmission::enter(Arc::clone(&ingress)).unwrap();
            ingress.load.store(MAX_TASKS_PER_SHARD, Ordering::Relaxed);
            assert!(spawn_protocol_owner_task(|_| panic!("full factory")).is_err());
            assert_eq!(ingress.load(), MAX_TASKS_PER_SHARD);
            ingress
                .load
                .store(MAX_TASKS_PER_SHARD - 1, Ordering::Relaxed);
            let dropped = Rc::new(Cell::new(false));
            spawn_protocol_owner_task(|route| {
                assert_eq!(current_protocol_task_route(), Some(route));
                let probe = DropProbe {
                    route,
                    dropped: Rc::clone(&dropped),
                };
                Box::pin(async move {
                    let _probe = probe;
                    std::future::pending::<()>().await;
                    Ok(())
                })
            })
            .unwrap();
            assert_eq!(ingress.load(), MAX_TASKS_PER_SHARD);
            assert!(spawn_protocol_owner_task(|_| panic!("overflow factory")).is_err());
            assert!(!dropped.get());
            drop(admission);
            assert!(dropped.get());
            assert_eq!(ingress.load(), MAX_TASKS_PER_SHARD - 1);
            assert_eq!(current_protocol_task_route(), None);
        });
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use std::time::{Duration, Instant};

    struct Stopped {
        route: VmProtocolTaskRoute,
        send: mpsc::Sender<bool>,
    }

    impl Drop for Stopped {
        fn drop(&mut self) {
            let _ = self
                .send
                .send(current_protocol_task_route() == Some(self.route));
        }
    }

    #[test]
    fn owner_task_outlives_socket_wakes_from_timer_and_drops_on_shutdown() {
        let listener = std_net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (progress, progressed) = mpsc::channel();
        let (stopped, shutdown) = mpsc::channel();
        let factory: VmProtocolTaskFactory = Arc::new(move |stream, parent| {
            let progress = progress.clone();
            let stopped = stopped.clone();
            Box::pin(async move {
                spawn_protocol_owner_task(|route| {
                    assert_ne!(route, parent);
                    assert_eq!(route.scheduler(), parent.scheduler());
                    let stopped = Stopped {
                        route,
                        send: stopped,
                    };
                    Box::pin(async move {
                        let _stopped = stopped;
                        protocol_sleep_until(Instant::now() + Duration::from_millis(20)).await;
                        assert_eq!(current_protocol_task_route(), Some(route));
                        progress.send(()).unwrap();
                        std::future::pending::<()>().await;
                        Ok(())
                    })
                })?;
                drop(stream);
                Ok(())
            })
        });
        let mut server = start_protocol_tasks_with_topology(
            listener,
            factory,
            VmSchedulerTopology::new(1).unwrap(),
        )
        .unwrap();
        let socket = std_net::TcpStream::connect(server.local_addr()).unwrap();
        drop(socket);
        progressed.recv_timeout(Duration::from_secs(3)).unwrap();
        server.stop().unwrap();
        assert!(shutdown.recv_timeout(Duration::from_secs(3)).unwrap());
    }
}
