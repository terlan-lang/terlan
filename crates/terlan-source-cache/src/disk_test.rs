use super::*;

fn value(cache: &DiskSourceCache, context: &[u8], source: &[u8]) -> (String, CacheStatus) {
    cache
        .get_or_try_insert(context, source, || {
            Ok::<_, ()>(String::from_utf8_lossy(source).into_owned())
        })
        .unwrap()
}

#[test]
fn reopens_exact_values_and_invalidates_source_context_and_revision() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sources.sqlite3");
    let cache = DiskSourceCache::open(&path, b"revision-a", 16, 4096).unwrap();
    assert_eq!(
        value(&cache, b"module.terl", b"one"),
        ("one".into(), CacheStatus::Miss)
    );
    drop(cache);
    let cache = DiskSourceCache::open(&path, b"revision-a", 16, 4096).unwrap();
    let hit = cache
        .get_or_try_insert::<String, ()>(b"module.terl", b"one", || {
            panic!("reparsed unchanged source")
        })
        .unwrap();
    assert_eq!(hit, ("one".into(), CacheStatus::Hit));
    assert_eq!(value(&cache, b"module.terl", b"two").1, CacheStatus::Miss);
    assert_eq!(value(&cache, b"script.terls", b"two").1, CacheStatus::Miss);
    let other = DiskSourceCache::open(&path, b"revision-b", 16, 4096).unwrap();
    assert_eq!(value(&other, b"module.terl", b"two").1, CacheStatus::Miss);
}

#[test]
fn corruption_is_a_miss_and_readonly_storage_preserves_producer_results() {
    let root = tempfile::tempdir().unwrap();
    let cache = DiskSourceCache::open(&root.path().join("cache"), b"v1", 4, 4096).unwrap();
    value(&cache, b"path", b"source");
    cache
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE artifacts SET payload = X'00'", [])
        .unwrap();
    assert_eq!(
        value(&cache, b"path", b"source"),
        ("source".into(), CacheStatus::Miss)
    );
    cache
        .connection
        .lock()
        .unwrap()
        .pragma_update(None, "query_only", true)
        .unwrap();
    assert_eq!(
        value(&cache, b"new", b"fresh"),
        ("fresh".into(), CacheStatus::Miss)
    );
    assert_eq!(value(&cache, b"new", b"fresh").1, CacheStatus::Miss);
    assert_eq!(value(&cache, b"path", b"source").1, CacheStatus::Hit);
}

#[test]
fn valid_payloads_cannot_be_substituted_between_source_identities() {
    let root = tempfile::tempdir().unwrap();
    let cache = DiskSourceCache::open(&root.path().join("cache"), b"v1", 4, 4096).unwrap();
    value(&cache, b"path", b"first");
    value(&cache, b"path", b"second");
    cache
        .connection
        .lock()
        .unwrap()
        .execute_batch(
            "UPDATE artifacts SET (payload, checksum) =
         (SELECT payload, checksum FROM artifacts ORDER BY used DESC LIMIT 1)
         WHERE used = (SELECT min(used) FROM artifacts);",
        )
        .unwrap();
    assert_eq!(
        value(&cache, b"path", b"first"),
        ("first".into(), CacheStatus::Miss)
    );
    assert_eq!(
        value(&cache, b"path", b"second"),
        ("second".into(), CacheStatus::Hit)
    );
}

#[test]
fn retention_bounds_entries_and_bytes_and_skips_oversized_results() {
    let root = tempfile::tempdir().unwrap();
    let cache = DiskSourceCache::open(&root.path().join("cache"), b"v1", 2, 12).unwrap();
    for source in [b"one", b"two", b"tri"] {
        value(&cache, b"path", source);
    }
    assert_eq!(value(&cache, b"path", b"tri").1, CacheStatus::Hit);
    assert_eq!(value(&cache, b"path", b"one").1, CacheStatus::Miss);
    for _ in 0..2 {
        assert_eq!(
            value(&cache, b"large", b"this exceeds the complete cache budget").1,
            CacheStatus::Miss
        );
    }
    let (entries, bytes): (i64, i64) = cache
        .connection
        .lock()
        .unwrap()
        .query_row(
            "SELECT count(*), sum(length(payload)) FROM artifacts",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(entries <= 2 && bytes <= 12);
}

#[test]
fn producer_failures_and_lossy_values_are_not_published() {
    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Lossy {
        visible: bool,
        #[serde(skip)]
        hidden: bool,
    }
    let root = tempfile::tempdir().unwrap();
    let cache = DiskSourceCache::open(&root.path().join("cache"), b"v1", 4, 4096).unwrap();
    for _ in 0..2 {
        assert_eq!(
            cache.get_or_try_insert::<String, _>(b"error", b"source", || Err("failure")),
            Err("failure")
        );
        let (value, status) = cache
            .get_or_try_insert(b"lossy", b"source", || {
                Ok::<_, ()>(Lossy {
                    visible: true,
                    hidden: true,
                })
            })
            .unwrap();
        assert!(value.hidden);
        assert_eq!(status, CacheStatus::Miss);
    }
}

#[test]
fn producers_can_reenter_the_cache_without_a_retention_lock() {
    let root = tempfile::tempdir().unwrap();
    let cache = DiskSourceCache::open(&root.path().join("cache"), b"v1", 4, 4096).unwrap();
    let result = cache
        .get_or_try_insert(b"outer", b"source", || {
            Ok::<_, ()>(value(&cache, b"inner", b"value").0)
        })
        .unwrap();
    assert_eq!(result, ("value".into(), CacheStatus::Miss));
}

#[test]
fn independent_connections_preserve_results_and_retention_limits() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    let first = DiskSourceCache::open(&path, b"v1", 4, 4096).unwrap();
    let second = DiskSourceCache::open(&path, b"v1", 4, 4096).unwrap();
    std::thread::scope(|scope| {
        for cache in [&first, &second] {
            scope.spawn(move || {
                for index in 0..20 {
                    let source = format!("source-{index}");
                    let (mut output, _) = value(cache, b"path", source.as_bytes());
                    assert_eq!(output, source);
                    output.push_str("caller mutation");
                }
            });
        }
    });
    let count: i64 = first
        .connection
        .lock()
        .unwrap()
        .query_row("SELECT count(*) FROM artifacts", [], |row| row.get(0))
        .unwrap();
    assert!(count <= 4);
    assert_eq!(value(&second, b"path", b"source-19").0, "source-19");
}

#[test]
fn unavailable_foreign_and_disabled_storage_do_not_get_replaced() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("foreign");
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE user_data(value TEXT); INSERT INTO user_data VALUES ('preserve');",
        )
        .unwrap();
    assert!(DiskSourceCache::open(&path, b"v1", 4, 4096).is_none());
    let value: String = connection
        .query_row("SELECT value FROM user_data", [], |row| row.get(0))
        .unwrap();
    assert_eq!(value, "preserve");
    let malformed = root.path().join("malformed");
    std::fs::write(&malformed, "not a database").unwrap();
    assert!(DiskSourceCache::open(&malformed, b"v1", 4, 4096).is_none());
    assert_eq!(
        std::fs::read_to_string(malformed).unwrap(),
        "not a database"
    );
    assert!(DiskSourceCache::open(&root.path().join("disabled"), b"v1", 0, 4096).is_none());
}

#[test]
fn cache_hits_preserve_recency_across_reopen_and_eviction() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    let cache = DiskSourceCache::open(&path, b"v1", 2, 4096).unwrap();
    assert_eq!(value(&cache, b"path", b"first").1, CacheStatus::Miss);
    assert_eq!(value(&cache, b"path", b"second").1, CacheStatus::Miss);
    assert_eq!(value(&cache, b"path", b"first").1, CacheStatus::Hit);
    drop(cache);
    let cache = DiskSourceCache::open(&path, b"v1", 2, 4096).unwrap();
    assert_eq!(value(&cache, b"path", b"third").1, CacheStatus::Miss);
    assert_eq!(value(&cache, b"path", b"first").1, CacheStatus::Hit);
    assert_eq!(value(&cache, b"path", b"third").1, CacheStatus::Hit);
    assert_eq!(value(&cache, b"path", b"second").1, CacheStatus::Miss);
}

#[test]
fn rejected_values_are_replaced_only_after_successful_recomputation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sources.sqlite3");
    let open = || DiskSourceCache::open(&path, b"frontend", 16, 4096).unwrap();
    let cache = open();
    value(&cache, b"graph", b"first");
    let failed =
        cache.get_or_try_insert_validated(b"graph", b"first", |_: &String| false, || Err("failed"));
    assert_eq!(failed, Err("failed"));
    assert_eq!(value(&cache, b"graph", b"first").1, CacheStatus::Hit);
    let replaced = cache.get_or_try_insert_validated(
        b"graph",
        b"first",
        |old: &String| old == "second",
        || Ok::<_, ()>(value(&cache, b"child", b"second").0),
    );
    assert_eq!(replaced, Ok(("second".to_owned(), CacheStatus::Miss)));
    drop(cache);
    assert_eq!(
        value(&open(), b"graph", b"first"),
        ("second".to_owned(), CacheStatus::Hit)
    );
}

#[test]
fn a_scan_keeps_later_hits_when_the_first_entry_was_evicted() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sources.sqlite3");
    let cache = DiskSourceCache::open(&path, b"rev", 3, 4096).unwrap();
    for source in [b"a", b"b", b"c", b"d"] {
        value(&cache, b"path", source);
    }
    let mut scan = cache.scan();
    for source in [b"a", b"b", b"c", b"d"] {
        let (text, status) = scan
            .get_or_try_insert(b"path", source, || {
                assert_eq!(source, b"a");
                Ok::<_, ()>(String::from("a"))
            })
            .unwrap();
        assert_eq!(text.as_bytes(), source);
        assert_eq!(
            status,
            if source == b"a" {
                CacheStatus::Miss
            } else {
                CacheStatus::Hit
            }
        );
    }
    scan.finish();
    assert_eq!(value(&cache, b"path", b"a").1, CacheStatus::Hit);
    assert_eq!(value(&cache, b"path", b"b").1, CacheStatus::Miss);
}

#[test]
fn cold_scans_bound_pending_and_persisted_artifacts() {
    let root = tempfile::tempdir().unwrap();
    for (entries, bytes) in [(2, 512), (32, 12)] {
        let path = root.path().join(entries.to_string());
        let cache = DiskSourceCache::open(&path, b"rev", entries, bytes).unwrap();
        let mut scan = cache.scan();
        for id in 0..15u8 {
            let result =
                scan.get_or_try_insert(b"path", &[id], || Ok::<_, ()>(String::from("test")));
            assert_eq!(result.unwrap().1, CacheStatus::Miss);
            assert!(scan.bytes <= bytes);
            assert!(scan.pending.len() <= entries);
        }
        scan.finish();
        let limits: (i64, i64) = cache
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*), sum(length(payload)) FROM artifacts",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(limits, (2, 12));
    }
}

#[test]
fn failed_and_unfinished_scans_cannot_publish_partial_results() {
    let root = tempfile::tempdir().unwrap();
    let cache = DiskSourceCache::open(&root.path().join("cache"), b"rev", 32, 4096).unwrap();
    let mut scan = cache.scan();
    let failure = scan.get_or_try_insert::<String, _>(b"path", b"a", || Err("failure"));
    assert_eq!(failure, Err("failure"));
    let _ = scan
        .get_or_try_insert(b"path", b"b", || Ok::<_, ()>(String::from("b")))
        .unwrap();
    drop(scan);
    for key in [b"a", b"b"] {
        assert_eq!(value(&cache, b"path", key).1, CacheStatus::Miss);
    }
}

#[test]
fn scan_refreshes_hits_together_in_visit_order() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    let cache = DiskSourceCache::open(&path, b"rev", 4, 4096).unwrap();
    for key in [b"a", b"b", b"c", b"d"] {
        value(&cache, b"path", key);
    }
    let observer = Connection::open(&path).unwrap();
    let newest = || -> i64 {
        observer
            .query_row("SELECT max(used) FROM artifacts", [], |row| row.get(0))
            .unwrap()
    };
    let initial = newest();
    let mut scan = cache.scan();
    for key in [b"b", b"a", b"c"] {
        assert_eq!(
            scan.get_or_try_insert(b"path", key, || Err::<String, _>(()))
                .unwrap()
                .1,
            CacheStatus::Hit
        );
        assert_eq!(newest(), initial);
    }
    scan.finish();
    assert_eq!(newest(), initial + 3);
    value(&cache, b"path", b"e");
    value(&cache, b"path", b"f");
    for key in [b"a", b"c", b"e", b"f"] {
        assert_eq!(value(&cache, b"path", key).1, CacheStatus::Hit);
    }
    assert_eq!(value(&cache, b"path", b"b").1, CacheStatus::Miss);
}

#[test]
fn a_failed_batch_neither_leaks_partial_writes_nor_loses_producer_results() {
    let root = tempfile::tempdir().unwrap();
    let cache = DiskSourceCache::open(&root.path().join("cache"), b"rev", 8, 4096).unwrap();
    cache.connection.lock().unwrap().execute_batch(
        "CREATE TRIGGER fail_second BEFORE INSERT ON artifacts WHEN (SELECT count(*) FROM artifacts) = 1
         BEGIN SELECT RAISE(ABORT, 'failed batch'); END;"
    ).unwrap();
    let mut scan = cache.scan();
    for key in [b"a", b"b"] {
        assert_eq!(
            scan.get_or_try_insert(b"path", key, || Ok::<_, ()>(7)),
            Ok((7, CacheStatus::Miss))
        );
    }
    scan.finish();
    let connection = cache.connection.lock().unwrap();
    let count: i64 = connection
        .query_row("SELECT count(*) FROM artifacts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn compressed_scan_reopens_every_entry_within_the_same_byte_budget() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sources");
    let source = "repeated syntax node ".repeat(120);
    let cache = DiskSourceCache::open(&path, b"revision", 32, 4096).unwrap();
    let mut scan = cache.scan();
    for id in 0..32u8 {
        let (_, status) = scan
            .get_or_try_insert(&[id], source.as_bytes(), || Ok::<_, ()>(source.clone()))
            .unwrap();
        assert_eq!(status, CacheStatus::Miss);
    }
    scan.finish();
    drop(cache);
    let cache = DiskSourceCache::open(&path, b"revision", 32, 4096).unwrap();
    for id in 0..32u8 {
        let (actual, status) = value(&cache, &[id], source.as_bytes());
        assert_eq!(status, CacheStatus::Hit);
        assert_eq!(actual, source);
    }
}

#[test]
fn compressed_entries_require_one_intact_frame_with_bounded_output() {
    let original = vec![b'a'; 4096];
    let frame = pack(original.clone());
    assert!(frame.len() < original.len());
    assert!(unpack(frame.clone(), 4095).is_none());
    assert!(unpack(frame[0..frame.len() - 1].to_vec(), 4096).is_none());
    assert!(unpack([frame.clone(), frame.clone()].concat(), 8192).is_none());
    assert_eq!(unpack(frame, 4096).unwrap(), original);
    assert_eq!(unpack(original.clone(), 4096).unwrap(), original);
}
