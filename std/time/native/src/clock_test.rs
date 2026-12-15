use super::*;

fn read(binding: &NativeBinding) -> i64 {
    let NativeValue::Int(value) = (binding.invoke)(&[]).unwrap() else {
        panic!("clock must return an Int")
    };
    value
}

#[test]
fn timestamp_boundaries_are_checked_without_truncation_or_saturation() {
    assert_eq!(unix_time_ns_at(UNIX_EPOCH).unwrap(), 0);
    for nanos in [1, 999_999_999, 1_000_000_000, i64::MAX as u64] {
        let elapsed = Duration::from_nanos(nanos);
        assert_eq!(nanoseconds(elapsed, "test").unwrap(), nanos as i64);
        assert_eq!(unix_time_ns_at(UNIX_EPOCH + elapsed).unwrap(), nanos as i64);
    }
    for elapsed in [Duration::from_nanos(i64::MAX as u64 + 1), Duration::MAX] {
        assert_eq!(
            nanoseconds(elapsed, "test").unwrap_err().code(),
            "dispatch.clock_overflow"
        );
    }
    assert_eq!(
        unix_time_ns_at(UNIX_EPOCH - Duration::from_nanos(1))
            .unwrap_err()
            .code(),
        "dispatch.clock_before_unix_epoch"
    );
    assert_eq!(
        unix_time_ns_at(UNIX_EPOCH + Duration::from_nanos(i64::MAX as u64 + 1))
            .unwrap_err()
            .code(),
        "dispatch.clock_overflow"
    );
}

#[test]
fn bindings_reject_arguments_before_reading_the_clock() {
    for binding in [&UNIX_TIME_NS, &MONOTONIC_TIME_NS] {
        assert_eq!(binding.arity, 0);
        for count in [1, 2, 16] {
            assert_eq!(
                (binding.invoke)(&vec![NativeValue::Unit; count])
                    .unwrap_err()
                    .code(),
                "native_package.arguments"
            );
        }
    }
}

#[test]
fn wall_clock_reads_host_time_in_nanoseconds() {
    let before = unix_time_ns().unwrap();
    let observed = read(&UNIX_TIME_NS);
    let after = unix_time_ns().unwrap();
    // A wall clock can move backwards; bound the sample in either direction.
    assert!((before.min(after)..=before.max(after)).contains(&observed));
}

#[test]
fn deadline_and_source_clock_share_one_origin() {
    let (deadline, timestamp) = deadline_after(Duration::from_millis(100)).unwrap();
    let before = monotonic_time_ns().unwrap();
    let remaining = i64::try_from(
        deadline
            .saturating_duration_since(Instant::now())
            .as_nanos(),
    )
    .unwrap();
    let after = monotonic_time_ns().unwrap();
    assert!(remaining <= (timestamp - before).max(0));
    assert!(remaining >= (timestamp - after).max(0));
    let (expired, timestamp) = deadline_after(Duration::ZERO).unwrap();
    assert!(expired <= Instant::now());
    assert!(timestamp <= monotonic_time_ns().unwrap());
    assert!(deadline_after(Duration::MAX).is_err());
}

#[test]
fn monotonic_origin_is_shared_across_threads_and_observations_are_not_cached() {
    let before = monotonic_time_ns().unwrap();
    std::thread::sleep(Duration::from_millis(2));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            std::thread::spawn(|| {
                let mut previous = read(&MONOTONIC_TIME_NS);
                for _ in 0..128 {
                    let current = read(&MONOTONIC_TIME_NS);
                    assert!(current >= previous);
                    previous = current;
                }
                previous
            })
        })
        .collect();
    let samples: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    let after = monotonic_time_ns().unwrap();
    assert!(after > before);
    for sample in samples {
        assert!(sample > before && sample <= after);
    }
}

#[test]
fn sleep_uses_elapsed_milliseconds_and_validates_input() {
    assert!((SLEEP_MS.invoke)(&[]).is_err());
    assert!((SLEEP_MS.invoke)(&[NativeValue::Bool(true)]).is_err());
    for (ms, expected) in [(-1, false), (0, true), (12, true)] {
        let start = Instant::now();
        let value = (SLEEP_MS.invoke)(&[NativeValue::Int(ms)]).unwrap();
        assert_eq!(value, NativeValue::Bool(expected));
        assert!(start.elapsed() >= Duration::from_millis(ms.max(0) as u64));
    }
}
