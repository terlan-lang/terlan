use super::*;

fn policy(strategy: &str, limit: i64, window: i64) -> ReplValue {
    ReplValue::Tuple(vec![
        ReplValue::Atom("supervisor".into()),
        ReplValue::Int(1),
        ReplValue::Atom(strategy.into()),
        ReplValue::Int(limit),
        ReplValue::Int(window),
    ])
}

fn spec(id: i64, order: i64, delay: i64) -> SourceChildSpec {
    SourceChildSpec {
        layout: crate::runtime::native_image::managed::SemanticTypeId::from_canonical(
            "fixture.Worker.ChildSpec",
        )
        .unwrap(),
        value: ReplValue::Tuple(vec![
            ReplValue::Atom("supervisor_child".into()),
            ReplValue::Int(id),
            ReplValue::Int(7),
            ReplValue::Atom("permanent".into()),
            ReplValue::Int(order),
            ReplValue::Int(delay),
            ReplValue::Int(delay),
            ReplValue::Int(0),
        ]),
    }
}

fn start(
    runtime: &mut VmSourceSupervision,
    processes: &mut VmProcessTable,
    owner: VmProcessId,
    policy: &ReplValue,
    spec: &SourceChildSpec,
) -> VmProcessId {
    runtime
        .start(
            processes,
            owner,
            policy,
            spec,
            None,
            VmProcessSource::new("fixture.Worker", "spawn_7", 0),
        )
        .unwrap()
}

fn crash(
    runtime: &mut VmSourceSupervision,
    processes: &mut VmProcessTable,
    timers: &mut VmTimerTable,
    pid: VmProcessId,
    now: u64,
) {
    let reason = VmExitReason::Error("fixture crash".into());
    processes.exit_process(pid, reason.clone()).unwrap();
    runtime.record_exit(pid, reason);
    let (root, id, reason, cleanup) = runtime.next_exit(now).unwrap();
    for child in cleanup {
        if !matches!(
            processes.get(child).map(|process| &process.state),
            Some(VmProcessState::Exited(_))
        ) {
            processes.exit_process(child, reason.clone()).unwrap();
        }
    }
    runtime
        .restart(processes, timers, root, &id, reason)
        .unwrap();
}

#[test]
fn rest_for_one_uses_declared_order_and_preserves_earlier_children() {
    let mut runtime = VmSourceSupervision::default();
    let mut processes = VmProcessTable::default();
    let mut timers = VmTimerTable::default();
    let owner = processes.spawn_root(VmProcessSource::new("fixture.Main", "main", 0));
    let policy = policy("rest_for_one", 3, 100);
    let last = start(&mut runtime, &mut processes, owner, &policy, &spec(1, 2, 0));
    let first = start(&mut runtime, &mut processes, owner, &policy, &spec(2, 0, 0));
    let middle = start(&mut runtime, &mut processes, owner, &policy, &spec(3, 1, 0));
    while runtime.take_ready().unwrap().is_some() {}
    crash(&mut runtime, &mut processes, &mut timers, middle, 0);
    assert_eq!(
        runtime
            .current(owner, &policy, &spec(2, 0, 0), &processes)
            .unwrap(),
        first
    );
    assert_ne!(
        runtime
            .current(owner, &policy, &spec(3, 1, 0), &processes)
            .unwrap(),
        middle
    );
    assert_ne!(
        runtime
            .current(owner, &policy, &spec(1, 2, 0), &processes)
            .unwrap(),
        last
    );
    assert!(runtime.take_ready().unwrap().is_some());
    assert!(runtime.take_ready().unwrap().is_some());
    assert!(runtime.take_ready().unwrap().is_none());
}

#[test]
fn stopping_a_pending_child_revokes_its_backoff_restart() {
    let mut runtime = VmSourceSupervision::default();
    let mut processes = VmProcessTable::default();
    let mut timers = VmTimerTable::default();
    let mut scheduler = crate::runtime::vm::scheduler::VmScheduler::default();
    let owner = processes.spawn_root(VmProcessSource::new("fixture.Main", "main", 0));
    let policy = policy("one_for_one", 3, 100);
    let declaration = spec(1, 0, 10);
    let child = start(&mut runtime, &mut processes, owner, &policy, &declaration);
    runtime.take_ready().unwrap();
    crash(&mut runtime, &mut processes, &mut timers, child, 0);
    assert!(runtime.take_ready().unwrap().is_none());
    runtime
        .stop(
            owner,
            &policy,
            &declaration,
            &mut processes,
            &mut timers,
            &mut scheduler,
        )
        .unwrap();
    for event in timers.advance_clock(&mut processes, &mut scheduler, 10) {
        runtime.timer_event(&mut processes, &event);
    }
    assert!(runtime.take_ready().unwrap().is_none());
    assert!(runtime
        .current(owner, &policy, &declaration, &processes)
        .is_err());
}

#[test]
fn restart_intensity_expires_at_the_window_boundary() {
    let mut runtime = VmSourceSupervision::default();
    let mut processes = VmProcessTable::default();
    let mut timers = VmTimerTable::default();
    let owner = processes.spawn_root(VmProcessSource::new("fixture.Main", "main", 0));
    let policy = policy("one_for_one", 1, 10);
    let declaration = spec(1, 0, 0);
    let first = start(&mut runtime, &mut processes, owner, &policy, &declaration);
    runtime.take_ready().unwrap();
    crash(&mut runtime, &mut processes, &mut timers, first, 0);
    let second = runtime.take_ready().unwrap().unwrap().pid;
    crash(&mut runtime, &mut processes, &mut timers, second, 10);
    let third = runtime.take_ready().unwrap().unwrap().pid;
    assert_ne!(second, third);
    assert_eq!(
        runtime
            .current(owner, &policy, &declaration, &processes)
            .unwrap(),
        third
    );
}

#[test]
fn owner_exit_revokes_all_children_and_pending_entries() {
    let mut runtime = VmSourceSupervision::default();
    let mut processes = VmProcessTable::default();
    let mut timers = VmTimerTable::default();
    let owner = processes.spawn_root(VmProcessSource::new("fixture.Main", "main", 0));
    let policy = policy("one_for_all", 3, 100);
    let child = start(&mut runtime, &mut processes, owner, &policy, &spec(1, 0, 0));
    assert_eq!(
        runtime
            .owner_exited(owner, &mut processes, &mut timers)
            .unwrap(),
        vec![child]
    );
    assert!(runtime.take_ready().unwrap().is_none());
}

#[test]
fn stopped_reaped_sibling_does_not_break_group_restart() {
    let mut runtime = crate::runtime::vm::actor::VmActorRuntime::default();
    let source = VmProcessSource::new("fixture.Worker", "spawn_7", 0);
    let owner = runtime.spawn_root(source.clone());
    let policy = policy("one_for_all", 3, 100);
    let first = spec(1, 0, 0);
    let second = spec(2, 1, 0);
    let old_first = runtime
        .start_supervised_child(owner, &policy, &first, None, source.clone())
        .unwrap();
    let old_second = runtime
        .start_supervised_child(owner, &policy, &second, None, source)
        .unwrap();
    runtime.take_supervised_start().unwrap();
    runtime.take_supervised_start().unwrap();
    runtime
        .stop_supervised_child(owner, &policy, &first)
        .unwrap();
    runtime.reap_exited_actors().unwrap();
    assert!(runtime.processes().get(old_first).is_none());
    runtime
        .exit_actor(old_second, VmExitReason::Error("fixture crash".into()))
        .unwrap();
    let replacement = runtime
        .take_supervised_start()
        .expect("stopped history must not enter restart selection")
        .unwrap();
    assert_ne!(replacement.pid, old_second);
    assert!(runtime.take_supervised_start().unwrap().is_none());
}

#[test]
fn child_without_a_cancellation_safepoint_is_terminated_at_the_deadline() {
    let mut runtime = crate::runtime::vm::actor::VmActorRuntime::default();
    let source = VmProcessSource::new("fixture.Worker", "spawn_7", 0);
    let owner = runtime.spawn_root(source.clone());
    let policy = policy("one_for_one", 3, 100);
    let mut declaration = spec(1, 0, 0);
    if let ReplValue::Tuple(fields) = &mut declaration.value {
        fields[7] = ReplValue::Int(10);
    }
    let child = runtime
        .start_supervised_child(owner, &policy, &declaration, None, source)
        .unwrap();
    runtime.take_supervised_start().unwrap();
    runtime
        .stop_supervised_child(owner, &policy, &declaration)
        .unwrap();

    // Advance the scheduler clock without letting the child acknowledge cancellation.
    runtime.advance_actor_timers(9);
    assert!(runtime.take_supervised_start().unwrap().is_none());
    assert!(runtime.is_alive(child));
    runtime.advance_actor_timers(10);
    assert!(runtime.take_supervised_start().unwrap().is_none());
    assert!(!runtime.is_alive(child));
    assert!(runtime.take_supervised_start().unwrap().is_none());
}

#[test]
fn owner_exit_terminates_a_child_already_waiting_for_shutdown() {
    let mut runtime = crate::runtime::vm::actor::VmActorRuntime::default();
    let source = VmProcessSource::new("fixture.Worker", "spawn_7", 0);
    let owner = runtime.spawn_root(source.clone());
    let policy = policy("one_for_one", 3, 100);
    let mut declaration = spec(1, 0, 0);
    if let ReplValue::Tuple(fields) = &mut declaration.value {
        fields[7] = ReplValue::Int(10);
    }
    let child = runtime
        .start_supervised_child(owner, &policy, &declaration, None, source)
        .unwrap();
    runtime.take_supervised_start().unwrap();
    runtime
        .stop_supervised_child(owner, &policy, &declaration)
        .unwrap();
    assert!(runtime.is_alive(child));
    runtime.exit_actor(owner, VmExitReason::Normal).unwrap();
    assert!(!runtime.is_alive(child));
    assert!(runtime.take_supervised_start().unwrap().is_none());
}

#[test]
fn source_errors_preserve_configuration_and_lifecycle_categories() {
    let mut runtime = VmSourceSupervision::default();
    let mut processes = VmProcessTable::default();
    let owner = processes.spawn_root(VmProcessSource::new("fixture.Main", "main", 0));
    let invalid = policy("unknown", 3, 100);
    let error = runtime
        .start(
            &mut processes,
            owner,
            &invalid,
            &spec(1, 0, 0),
            None,
            VmProcessSource::new("fixture.Worker", "spawn_7", 0),
        )
        .unwrap_err();
    assert_eq!(error.kind(), Configuration);
    assert!(runtime.roots.is_empty());
    let root = policy("one_for_one", 3, 100);
    let child = start(&mut runtime, &mut processes, owner, &root, &spec(1, 0, 0));
    processes.exit_process(child, VmExitReason::Normal).unwrap();
    let error = runtime
        .current(owner, &root, &spec(1, 0, 0), &processes)
        .unwrap_err();
    assert_eq!(error.kind(), ChildLifecycle);
    assert_eq!(error.message(), "child has no running process");
}

#[path = "typed_test.rs"]
mod typed;

#[test]
fn temporary_children_release_timers_and_monitors_on_every_exit_path() {
    enum Finish {
        Return,
        Fail,
        Cancel,
        ParentExit,
    }
    for finish in [
        Finish::Return,
        Finish::Fail,
        Finish::Cancel,
        Finish::ParentExit,
    ] {
        let mut runtime = crate::runtime::vm::actor::VmActorRuntime::default();
        let source = VmProcessSource::new("fixture.Worker", "spawn_7", 0);
        let owner = runtime.spawn_root(source.clone());
        let observer = runtime.spawn_root(source.clone());
        let policy = policy("one_for_one", 4, 100);
        let mut declaration = spec(1, 0, 0);
        let ReplValue::Tuple(fields) = &mut declaration.value else {
            unreachable!()
        };
        fields[3] = ReplValue::Atom("temporary".into());
        let child = runtime
            .start_supervised_child(owner, &policy, &declaration, None, source)
            .unwrap();
        assert_eq!(runtime.take_supervised_start().unwrap().unwrap().pid, child);
        let watch = runtime.monitor_actor(observer, child).unwrap();
        runtime.monitor_actor(owner, child).unwrap();
        runtime
            .send_after(child, observer, ReplValue::Int(7), 0, 5)
            .unwrap();
        let unrelated = runtime
            .send_after(observer, observer, ReplValue::Int(8), 0, 9)
            .unwrap();
        assert_eq!(runtime.timer_snapshots().len(), 2);
        assert_eq!(
            runtime.failure_snapshot(child).unwrap().monitored_by.len(),
            2
        );
        match finish {
            Finish::Return => {
                runtime.exit_actor(child, VmExitReason::Normal).unwrap();
            }
            Finish::Fail => {
                runtime
                    .exit_actor(child, VmExitReason::Error("task".into()))
                    .unwrap();
            }
            Finish::Cancel => {
                runtime
                    .stop_supervised_child(owner, &policy, &declaration)
                    .unwrap();
            }
            Finish::ParentExit => {
                runtime.exit_actor(owner, VmExitReason::Normal).unwrap();
            }
        }
        assert!(!runtime.is_alive(child));
        assert!(runtime.take_supervised_start().unwrap().is_none());
        assert!(runtime
            .failure_snapshot(observer)
            .unwrap()
            .monitoring
            .is_empty());
        if runtime.is_alive(owner) {
            assert!(runtime
                .failure_snapshot(owner)
                .unwrap()
                .monitoring
                .is_empty());
        }
        assert!(!runtime
            .demonitor_actor_by_id(observer, watch.as_u64())
            .unwrap());
        runtime.reap_exited_actors().unwrap();
        assert!(runtime.processes().get(child).is_none());
        assert_eq!(runtime.timer_snapshots().len(), 1);
        assert_eq!(runtime.timer_snapshots()[0].id, unrelated);
        runtime.advance_actor_timers(5);
        assert_eq!(runtime.processes().get(observer).unwrap().mailbox_len(), 0);
    }
}

#[test]
fn finished_siblings_stay_retired_through_immediate_and_delayed_group_restarts() {
    for strategy in ["one_for_all", "rest_for_one"] {
        for delay in [0, 5] {
            for class in ["temporary", "transient"] {
                let mut runtime = crate::runtime::vm::actor::VmActorRuntime::default();
                let source = VmProcessSource::new("fixture.Worker", "spawn_7", 0);
                let owner = runtime.spawn_root(source.clone());
                let policy = policy(strategy, 3, 100);
                let first = spec(1, 0, delay);
                let mut second = spec(2, 1, 0);
                let ReplValue::Tuple(fields) = &mut second.value else {
                    unreachable!()
                };
                fields[3] = ReplValue::Atom(class.into());
                let failed = runtime
                    .start_supervised_child(owner, &policy, &first, None, source.clone())
                    .unwrap();
                let finished = runtime
                    .start_supervised_child(owner, &policy, &second, None, source)
                    .unwrap();
                assert_eq!(
                    runtime.take_supervised_start().unwrap().unwrap().pid,
                    failed
                );
                assert_eq!(
                    runtime.take_supervised_start().unwrap().unwrap().pid,
                    finished
                );
                runtime.exit_actor(finished, VmExitReason::Normal).unwrap();
                assert!(runtime.take_supervised_start().unwrap().is_none());
                runtime.reap_exited_actors().unwrap();
                assert!(runtime.processes().get(finished).is_none());
                runtime
                    .exit_actor(failed, VmExitReason::Error("restart".into()))
                    .unwrap();
                if delay > 0 {
                    assert!(runtime.take_supervised_start().unwrap().is_none());
                    runtime.advance_actor_timers(delay as u64);
                }
                let replacement = runtime.take_supervised_start().unwrap().unwrap();
                assert_ne!(replacement.pid, failed);
                assert_eq!(
                    runtime
                        .current_supervised_child(owner, &policy, &first)
                        .unwrap(),
                    replacement.pid
                );
                assert!(runtime
                    .current_supervised_child(owner, &policy, &second)
                    .is_err());
                assert!(runtime.take_supervised_start().unwrap().is_none());
            }
        }
    }
}
