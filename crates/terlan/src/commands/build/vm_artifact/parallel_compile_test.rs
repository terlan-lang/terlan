//! Tests for bounded deterministic frontend compilation.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Barrier;

use super::parallel_compile::{
    run_indexed_bounded, run_indexed_bounded_with_state, run_indexed_with_worker_states,
    ParallelTaskError,
};

/// Proves bounded workers execute concurrently and restore input order.
#[test]
fn indexed_parallel_tasks_are_bounded_and_deterministically_ordered() {
    let inputs = (0usize..8).collect::<Vec<_>>();
    let barrier = Barrier::new(4);
    let active = AtomicUsize::new(0);
    let maximum = AtomicUsize::new(0);

    let outputs = run_indexed_bounded(&inputs, 4, |value| {
        let current = active.fetch_add(1, Ordering::SeqCst) + 1;
        maximum.fetch_max(current, Ordering::SeqCst);
        if *value < 4 {
            barrier.wait();
        }
        active.fetch_sub(1, Ordering::SeqCst);
        Ok::<_, ()>(value * 10)
    })
    .expect("execute bounded tasks");

    assert_eq!(outputs, vec![0, 10, 20, 30, 40, 50, 60, 70]);
    assert_eq!(maximum.load(Ordering::SeqCst), 4);
}

/// Proves zero worker limits normalize safely and empty sets spawn no work.
#[test]
fn indexed_parallel_tasks_normalize_zero_workers_and_empty_inputs() {
    let inputs = vec![3usize, 1, 2];
    let outputs = run_indexed_bounded(&inputs, 0, |value| Ok::<_, ()>(value + 1))
        .expect("execute normalized single worker");
    assert_eq!(outputs, vec![4, 2, 3]);

    let empty = run_indexed_bounded::<usize, usize, (), _>(&[], 8, |value| Ok(*value))
        .expect("execute empty task set");
    assert!(empty.is_empty());
}

/// Proves task failure selection follows source order, not worker join order.
#[test]
fn indexed_parallel_tasks_return_the_lowest_indexed_failure() {
    let inputs = (0usize..8).collect::<Vec<_>>();

    let error = run_indexed_bounded(&inputs, 4, |value| match value {
        2 => Err("source-two"),
        5 => Err("source-five"),
        _ => Ok(*value),
    })
    .expect_err("task set must fail");

    assert_eq!(error, ParallelTaskError::Task("source-two"));
}

/// A fatal frontend diagnostic prevents later work from entering compilation.
#[test]
fn indexed_parallel_tasks_stop_admitting_work_after_failure() {
    let inputs = (0usize..8).collect::<Vec<_>>();
    let calls = AtomicUsize::new(0);

    let error = run_indexed_bounded(&inputs, 1, |value| {
        calls.fetch_add(1, Ordering::SeqCst);
        if *value == 2 {
            Err("fatal-interface-diagnostic")
        } else {
            Ok(*value)
        }
    })
    .expect_err("task set must fail");

    assert_eq!(error, ParallelTaskError::Task("fatal-interface-diagnostic"));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

/// Proves simultaneous worker panics become one typed orchestration failure.
#[test]
fn indexed_parallel_tasks_report_worker_panics() {
    let inputs = vec![0usize, 1, 2];

    let error = run_indexed_bounded(&inputs, 3, |value| {
        assert_eq!(*value, 0, "intentional worker panic");
        Ok::<_, ()>(*value)
    })
    .expect_err("worker panic must fail the task set");

    assert_eq!(error, ParallelTaskError::WorkerPanicked);
}

#[test]
fn frontend_state_is_private_to_each_worker_and_dropped_between_batches() {
    let inputs = [0, 1, 2, 3, 4, 5];
    for _ in 0..2 {
        let outputs = run_indexed_bounded_with_state(&inputs, 2, |index, seen: &mut Vec<usize>| {
            let previous = seen.last().copied();
            seen.push(*index);
            Ok::<_, ()>(previous)
        })
        .unwrap();
        assert_eq!(outputs, [None, None, Some(0), Some(1), Some(2), Some(3)]);
    }
}

#[test]
fn worker_state_survives_only_frontiers_in_the_same_traversal() {
    for _ in 0..2 {
        let mut states = Vec::new();
        let mut visit = |inputs: &[usize]| {
            run_indexed_with_worker_states(
                inputs,
                2,
                &mut states,
                |index, slot: &mut Option<usize>| Ok::<_, ()>(slot.replace(*index)),
            )
            .unwrap()
        };
        assert_eq!(visit(&[1, 2]), [None, None]);
        assert_eq!(visit(&[3]), [Some(1)]);
        assert!(visit(&[]).is_empty());
        assert_eq!(visit(&[4, 5]), [Some(3), Some(2)]);
    }
}
