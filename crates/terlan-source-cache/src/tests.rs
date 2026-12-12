use super::*;
use std::cell::Cell;

#[test]
fn exact_source_and_context_reuse_an_independent_value() {
    let cache = SourceCache::new(4, 1024);
    let builds = Cell::new(0);
    let parse = |context: &[u8], source: &[u8]| {
        cache
            .get_or_try_insert(context, source, || {
                builds.set(builds.get() + 1);
                Ok::<_, ()>(vec![String::from_utf8_lossy(source).into_owned()])
            })
            .unwrap()
    };
    let mut first = parse(b"module", b"old");
    first[0] = "mutated".into();
    assert_eq!(parse(b"module", b"old"), ["old"]);
    assert_eq!(builds.get(), 1);
    assert_eq!(parse(b"module", b"new"), ["new"]);
    assert_eq!(parse(b"script", b"new"), ["new"]);
    assert_eq!(builds.get(), 3);
}

#[test]
fn source_and_context_boundaries_cannot_alias() {
    let cache = SourceCache::new(4, 1024);
    assert_eq!(
        cache.get_or_try_insert(b"a", b"bc", || Ok::<_, ()>(1)),
        Ok(1)
    );
    assert_eq!(
        cache.get_or_try_insert(b"ab", b"c", || Ok::<_, ()>(2)),
        Ok(2)
    );
}

#[test]
fn failures_do_not_publish_success_or_hide_later_recovery() {
    let cache = SourceCache::new(4, 1024);
    assert_eq!(
        cache.get_or_try_insert::<String, _>(b"x", b"bad", || Err("parse")),
        Err("parse")
    );
    assert!(cache.state.lock().unwrap().values.is_empty());
    assert_eq!(
        cache.get_or_try_insert(b"x", b"bad", || Ok::<_, ()>("recovered".to_owned())),
        Ok("recovered".to_owned())
    );
}

#[test]
fn eviction_and_oversized_values_preserve_results_and_bounds() {
    let cache = SourceCache::new(2, 10);
    for (source, value) in [(b"a", "aaa"), (b"b", "bbb"), (b"c", "ccc")] {
        assert_eq!(
            cache
                .get_or_try_insert(b"x", source, || Ok::<_, ()>(value.to_owned()))
                .unwrap(),
            value
        );
        let state = cache.state.lock().unwrap();
        assert!(state.values.len() <= 2);
        assert!(state.bytes <= 10);
    }
    let builds = Cell::new(0);
    for _ in 0..2 {
        let value = cache
            .get_or_try_insert(b"x", b"large", || {
                builds.set(builds.get() + 1);
                Ok::<_, ()>("too large to retain".to_owned())
            })
            .unwrap();
        assert_eq!(value, "too large to retain");
    }
    assert_eq!(builds.get(), 2);
    // FIFO evicted a, so a changed producer is observed rather than stale data.
    assert_eq!(
        cache
            .get_or_try_insert(b"x", b"a", || Ok::<_, ()>("new".to_owned()))
            .unwrap(),
        "new"
    );
}

#[test]
fn disabled_retention_still_runs_the_producer() {
    for (entries, bytes) in [(0, 100), (100, 0)] {
        let cache = SourceCache::new(entries, bytes);
        for value in 0..2 {
            assert_eq!(
                cache.get_or_try_insert(b"x", b"same", || Ok::<_, ()>(value)),
                Ok(value)
            );
        }
        assert!(cache.state.lock().unwrap().values.is_empty());
    }
}

#[test]
fn concurrent_publication_stays_bounded_without_locking_producers() {
    let cache = SourceCache::new(2, 32);
    std::thread::scope(|scope| {
        for worker in 0..8 {
            let cache = &cache;
            scope.spawn(move || {
                for input in 0..20_u8 {
                    let source = [worker, input];
                    let result = cache
                        .get_or_try_insert(b"x", &source, || {
                            // A producer can use another context in the same cache.
                            cache.get_or_try_insert(b"nested", &source, || {
                                Ok::<_, ()>(source.to_vec())
                            })
                        })
                        .unwrap();
                    assert_eq!(result, source);
                }
            });
        }
    });
    let state = cache.state.lock().unwrap();
    assert!(state.values.len() <= 2);
    assert!(state.bytes <= 32);
    assert_eq!(state.order.len(), state.values.len());
    assert_eq!(
        state.bytes,
        state
            .values
            .values()
            .map(|bytes| bytes.len())
            .sum::<usize>()
    );
}

#[test]
fn lossy_serialization_cannot_change_a_cached_result() {
    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Value {
        #[serde(skip)]
        slots: Vec<Option<String>>,
    }
    let cache = SourceCache::new(4, 1024);
    let calls = Cell::new(0);
    for _ in 0..2 {
        let value = cache
            .get_or_try_insert(b"x", b"same", || {
                calls.set(calls.get() + 1);
                Ok::<_, ()>(Value { slots: vec![None] })
            })
            .unwrap();
        assert_eq!(value.slots, vec![None]);
    }
    assert_eq!(calls.get(), 2);
    assert!(cache.state.lock().unwrap().values.is_empty());
}
