//! Idle worker termination must not strand another owner's queued event.
use super::*;
use std::io::{self, Read};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Barrier,
};
use std::task::Wake;

use super::super::{postgres::Projection, postgres_transport};
use crate::runtime::vm::{
    execution_shard_epoch::{
        VmShardEpochOperation, VmShardOperationId, VmShardOperationKind, VmShardReplayPolicy,
    },
    execution_shard_protocol::VmShardEpoch,
    process::{VmProcessSource, VmProcessTable},
};

fn pending(owner: VmProcessId) -> Pending<(), Projection> {
    Pending {
        owner,
        payload: (),
        projection: Projection::Unit,
        context: VmCapabilityRequestContext::new(
            VmCapabilityId::new("postgres").unwrap(),
            VmShardEpochOperation::new(
                VmShardOperationId::new(1).unwrap(),
                VmShardEpoch::new(1).unwrap(),
                VmShardOperationKind::CapabilityCompletion,
                VmShardReplayPolicy::AtMostOnce,
            ),
        )
        .unwrap(),
    }
}

#[test]
fn capacity_rejection_is_distinct_from_lost_database_worker() {
    let mut processes = VmProcessTable::default();
    let mut workers = postgres_transport::Workers::<()>::default();
    let owners = (0..17)
        .map(|_| processes.spawn_root(VmProcessSource::new("app.Resource", "call", 0)))
        .collect::<Vec<_>>();
    for owner in &owners[..16] {
        workers.owners.insert(owner.as_u64(), None);
    }
    let capacity = workers
        .submit("unused", vec![], pending(owners[16]))
        .unwrap_err();
    assert!(capacity
        .to_string()
        .starts_with("error[postgres.resource_limit]:"));
    let lost = workers
        .submit("unused", vec![], pending(owners[0]))
        .unwrap_err();
    assert!(lost
        .to_string()
        .starts_with("error[postgres.indeterminate]:"));
    assert_eq!(workers.owners.len(), 16);
    assert!(workers.owners.values().all(Option::is_none));
    workers.close_owner(owners[0].as_u64());
    assert_eq!(workers.owners.len(), 15);
}

struct EndOfStream(Arc<Barrier>);
impl Read for EndOfStream {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        self.0.wait();
        Ok(0)
    }
}
struct Notifications(AtomicUsize, std::thread::Thread);
impl Wake for Notifications {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
        self.1.unpark();
    }
}
#[test]
fn losing_an_idle_worker_drains_other_ready_owners_in_the_same_poll() {
    let barrier = Arc::new(Barrier::new(3));
    let notifications = Arc::new(Notifications(AtomicUsize::new(0), std::thread::current()));
    let waker = Waker::from(notifications.clone());
    let mut workers = Workers::<(), ()>::new(Policy {
        request_limit: None,
        request_use: |_| RequestUse::Ordinary,
        capability: "package-native",
        worker_class: "fast",
        identity: "resource-test",
        error_code: "resource_worker.lost",
        capacity_error_code: "resource_worker.resource_limit",
        loss_context: "resources revoked",
    });
    for owner in [1, 2] {
        let identity = VmCapabilityWorkerIdentity::new(
            VmCapabilityWorkerId::new(format!("test-{owner}")).unwrap(),
            VmCapabilityWorkerGeneration::new(1).unwrap(),
        );
        let client = VmCapabilityWorkerClient::from_test_streams(
            identity,
            &["postgres"],
            1,
            io::sink(),
            EndOfStream(barrier.clone()),
        )
        .unwrap();
        let pool =
            VmCapabilityWorkerPool::new(vec![VmCapabilityWorkerPoolSlot::new(client, 1).unwrap()])
                .unwrap();
        let pump = VmCapabilityWorkerEventPump::new(pool);
        pump.register_event_waker(&waker);
        workers.owners.insert(
            owner,
            Some(Worker {
                pump,
                budget: RequestBudget::new(1),
                state: State::Idle,
            }),
        );
    }
    barrier.wait();
    let deadline = Instant::now() + Duration::from_secs(5);
    while notifications.0.load(Ordering::SeqCst) != 2 {
        assert!(Instant::now() < deadline, "worker EOF was not published");
        std::thread::park_timeout(Duration::from_millis(10));
    }
    assert!(workers.poll().unwrap().is_none());
    assert!(workers.owners.values().all(Option::is_none));
}

#[test]
fn postgres_field_reads_share_a_finite_budget_with_reserved_rollback() {
    let workers = postgres_transport::Workers::<()>::default();
    let limit = workers.policy.request_limit.expect("database request cap");
    let usage = workers.policy.request_use;
    let mut budget = RequestBudget::new(limit);
    budget.completed(usage("runtime.postgres.connect"), true);
    budget.completed(usage("runtime.postgres.begin"), true);
    for _ in 0..1_025 {
        for operation in ["runtime.postgres.query_one", "runtime.postgres.int"] {
            assert!(budget.admits(usage(operation)));
            budget.completed(usage(operation), true);
        }
    }
    for _ in 1..budget.remaining {
        budget.completed(usage("runtime.postgres.int"), false);
    }
    assert!(!budget.admits(usage("runtime.postgres.execute")));
    let rollback = usage("runtime.postgres.rollback");
    assert!(budget.admits(rollback));
    budget.completed(rollback, true);
    assert_eq!(budget.remaining, 0);
}

#[test]
fn nested_transactions_keep_independent_terminal_requests() {
    use RequestUse::*;
    let mut budget = RequestBudget::new(5);
    assert!(!budget.admits(Finish));
    for _ in 0..2 {
        assert!(budget.admits(Open));
        budget.completed(Open, true);
    }
    assert!(!budget.admits(Open));
    assert!(budget.admits(Ordinary));
    budget.completed(Ordinary, false);
    assert!(!budget.admits(Ordinary));
    for success in [false, true] {
        assert!(budget.admits(Finish));
        budget.completed(Finish, success);
        assert!(!budget.admits(Ordinary));
    }
    assert!(!budget.admits(Finish));
    assert_eq!(budget.remaining, 0);
}

#[test]
fn failed_begin_charges_one_request_without_reserving_a_finish() {
    let mut budget = RequestBudget::new(2);
    assert!(budget.admits(RequestUse::Open));
    budget.completed(RequestUse::Open, false);
    assert!(!budget.admits(RequestUse::Open));
    assert!(!budget.admits(RequestUse::Finish));
    assert!(budget.admits(RequestUse::Ordinary));
}

#[test]
fn exhausted_owner_receives_a_local_reply_without_spending_rollback_credit() {
    let mut processes = VmProcessTable::default();
    let owner = processes.spawn_root(VmProcessSource::new("app.Resource", "call", 0));
    let mut workers = postgres_transport::Workers::<()>::default();
    let identity = VmCapabilityWorkerIdentity::new(
        VmCapabilityWorkerId::new("postgres-budget").unwrap(),
        VmCapabilityWorkerGeneration::new(1).unwrap(),
    );
    let client = VmCapabilityWorkerClient::from_test_streams(
        identity,
        &["postgres"],
        1,
        io::sink(),
        io::empty(),
    )
    .unwrap();
    let pool =
        VmCapabilityWorkerPool::new(vec![VmCapabilityWorkerPoolSlot::new(client, 1).unwrap()])
            .unwrap();
    let mut budget = RequestBudget::new(2);
    budget.completed((workers.policy.request_use)("runtime.postgres.begin"), true);
    workers.owners.insert(
        owner.as_u64(),
        Some(Worker {
            pump: VmCapabilityWorkerEventPump::new(pool),
            budget,
            state: State::Idle,
        }),
    );

    let notifications = Arc::new(Notifications(AtomicUsize::new(0), std::thread::current()));
    let waker = Waker::from(notifications.clone());
    for operation in ["runtime.postgres.execute", "runtime.postgres.begin"] {
        workers.submit(operation, vec![], pending(owner)).unwrap();
        assert!(workers.submit(operation, vec![], pending(owner)).is_err());
        workers.register_owner_waker(owner, &waker);
        assert_eq!(workers.idle_duration(), Duration::ZERO);
        let completion = workers.poll().unwrap().unwrap();
        assert_eq!(completion.pending.owner, owner);
        assert!(
            matches!(completion.reply, NativeBoundaryReplyTerm::Error { code, .. }
            if code == "postgres.resource_limit")
        );
    }
    assert_eq!(notifications.0.load(Ordering::SeqCst), 2);
    let worker = workers.owners[&owner.as_u64()].as_ref().unwrap();
    assert_eq!(worker.pump.pending_len(), 0);
    assert_eq!(worker.budget.remaining, 1);
    for operation in ["runtime.postgres.rollback", "runtime.postgres.commit"] {
        assert!(worker
            .budget
            .admits((workers.policy.request_use)(operation)));
    }
}
