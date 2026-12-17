use std::fs;

use tempfile::tempdir;

use super::{
    path, publish, read_all_interfaces, read_interface, read_manifest, CheckedReader, Manifest,
    Publication,
};

fn publication(module: &str, interface: &str, source_hash: u64) -> Publication {
    Publication {
        module: module.to_string(),
        interface: interface.as_bytes().to_vec(),
        manifest: Some(Manifest {
            syntax_schema: "syntax-v1".to_string(),
            syntax_algorithm: "sha256".to_string(),
            syntax_fingerprint: "abc".to_string(),
            source_hash,
            interface_hash: 2,
            interface_doc_hash: 3,
            dependencies: vec![("std.core.Int".to_string(), u64::MAX)],
        }),
    }
}

#[test]
fn one_artifact_round_trips() {
    let root = tempdir().unwrap();
    publish(
        root.path(),
        &[publication("app.Main", "module app.Main.", 1)],
    )
    .unwrap();

    assert_eq!(
        read_interface(root.path(), "app.Main").unwrap(),
        b"module app.Main."
    );
    assert_eq!(
        read_manifest(root.path(), "app.Main").unwrap().source_hash,
        1
    );
    assert_eq!(read_all_interfaces(root.path()).len(), 1);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn checked_reader_observes_committed_pairs_and_invalidation() {
    let root = tempdir().unwrap();
    let dir = root.path();
    assert!(CheckedReader::open(dir).is_none());
    publish(dir, &[publication("app.Main", "one", 1)]).unwrap();
    let reader = CheckedReader::open(dir).unwrap();
    assert!(reader.read("app.Missing").is_none());
    for (text, hash) in [("one", 1), ("two", 2)] {
        publish(dir, &[publication("app.Main", text, hash)]).unwrap();
        let (manifest, bytes) = reader.read("app.Main").unwrap();
        assert_eq!(
            (manifest.source_hash, bytes.as_slice()),
            (hash, text.as_bytes())
        );
    }
    let mut pending = publication("app.Main", "three", 3);
    pending.manifest = None;
    publish(dir, &[pending]).unwrap();
    assert!(reader.read("app.Main").is_none());
}

#[test]
fn invalid_batch_preserves_previous_generation() {
    let root = tempdir().unwrap();
    publish(root.path(), &[publication("app.Main", "old", 1)]).unwrap();
    let mut invalid = publication("app.Other", "new", 2);
    invalid.interface = vec![0; 16 * 1024 * 1024 + 1];

    assert!(publish(root.path(), &[publication("app.Main", "new", 3), invalid]).is_err());
    assert_eq!(read_interface(root.path(), "app.Main").unwrap(), b"old");
    assert!(read_interface(root.path(), "app.Other").is_none());
}

#[test]
fn interface_only_updates_preserve_or_invalidate_manifests() {
    let root = tempdir().unwrap();
    publish(root.path(), &[publication("app.Main", "stable", 7)]).unwrap();
    publish(
        root.path(),
        &[Publication {
            module: "app.Main".into(),
            interface: b"stable".to_vec(),
            manifest: None,
        }],
    )
    .unwrap();
    assert_eq!(
        read_manifest(root.path(), "app.Main").unwrap().source_hash,
        7
    );

    publish(
        root.path(),
        &[Publication {
            module: "app.Main".into(),
            interface: b"changed".to_vec(),
            manifest: None,
        }],
    )
    .unwrap();
    assert!(read_manifest(root.path(), "app.Main").is_none());
}

#[test]
fn corrupt_artifact_is_a_cache_miss() {
    let root = tempdir().unwrap();
    fs::write(path(root.path()), b"not sqlite").unwrap();
    assert!(read_interface(root.path(), "app.Main").is_none());
    assert!(read_manifest(root.path(), "app.Main").is_none());
    assert!(read_all_interfaces(root.path()).is_empty());
}

#[test]
fn directory_refresh_only_retires_its_own_missing_interfaces() {
    let cache = tempdir().unwrap();
    let first = tempdir().unwrap();
    let second = tempdir().unwrap();
    let scan = |root: &std::path::Path, entries: &[Publication]| {
        super::publish_directory(cache.path(), root, entries).unwrap();
    };
    let gone = publication("app.Gone", "gone", 1);
    let moved = publication("app.Moved", "before", 2);
    let shared = publication("app.Shared", "managed", 3);
    let retained = publication("app.StillHere", "stable", 4);
    scan(first.path(), &[gone, moved, shared, retained.clone()]);
    scan(second.path(), &[publication("app.Moved", "after", 5)]);
    publish(
        cache.path(),
        &[Publication {
            module: "app.Shared".into(),
            interface: b"external".to_vec(),
            manifest: None,
        }],
    )
    .unwrap();
    scan(&first.path().join("."), &[retained]);
    assert!(read_interface(cache.path(), "app.Gone").is_none());
    assert!(read_manifest(cache.path(), "app.Gone").is_none());
    assert_eq!(
        read_manifest(cache.path(), "app.StillHere")
            .unwrap()
            .source_hash,
        4
    );
    scan(first.path(), &[]);
    assert_eq!(
        read_all_interfaces(cache.path()),
        vec![
            ("app.Moved".to_owned(), b"after".to_vec()),
            ("app.Shared".to_owned(), b"external".to_vec()),
        ]
    );
}

#[test]
fn checked_source_preserves_only_the_matching_directory_owner() {
    let cache = tempdir().unwrap();
    let first = tempdir().unwrap();
    let second = tempdir().unwrap();
    let local = publication("app.Local", "stable", 1);
    let moved = publication("app.Moved", "stable", 2);
    let bundle = publication("app.Standalone", "stable", 3);
    super::publish_directory(
        cache.path(),
        first.path(),
        &[local.clone(), moved.clone(), bundle.clone()],
    )
    .unwrap();
    for (root, entry) in [(&first, &local), (&second, &moved)] {
        let file = root.path().join("source.terl");
        fs::write(&file, "").unwrap();
        super::publish_checked_source(cache.path(), &file, entry).unwrap();
    }
    publish(cache.path(), &[bundle]).unwrap();
    super::publish_directory(cache.path(), first.path(), &[]).unwrap();
    assert!(read_interface(cache.path(), "app.Local").is_none());
    assert!(read_manifest(cache.path(), "app.Moved").is_some());
    assert!(read_manifest(cache.path(), "app.Standalone").is_some());
}

#[test]
fn concurrent_checked_sources_keep_their_directory_owners() {
    let cache = tempdir().unwrap();
    let roots = (0..4).map(|_| tempdir().unwrap()).collect::<Vec<_>>();
    let start = std::sync::Barrier::new(roots.len());
    std::thread::scope(|scope| {
        for (index, root) in roots.iter().enumerate() {
            let cache = cache.path();
            let start = &start;
            scope.spawn(move || {
                let module = format!("demo.Module{index}");
                let source = root.path().join("Main.terl");
                fs::write(&source, "source").unwrap();
                start.wait();
                for version in 0..8 {
                    let entry = publication(&module, "checked", version);
                    super::publish_directory(cache, root.path(), std::slice::from_ref(&entry))
                        .unwrap();
                    super::publish_checked_source(cache, &source, &entry).unwrap();
                }
            });
        }
    });
    for (index, root) in roots.iter().enumerate() {
        let module = format!("demo.Module{index}");
        assert_eq!(read_manifest(cache.path(), &module).unwrap().source_hash, 7);
        super::publish_directory(cache.path(), root.path(), &[]).unwrap();
        assert!(read_interface(cache.path(), &module).is_none());
    }
}

#[test]
fn complete_inventory_retires_only_missing_interfaces_and_their_manifests() {
    let dir = tempdir().unwrap();
    let cache = dir.path().join("focused");
    let old = publication("app.Old", "old", 1);
    let sibling = publication("app.Sibling", "live", 2);
    let live = std::collections::BTreeSet::from([sibling.module.clone()]);
    super::retain_inventory(&cache, &live).unwrap();
    assert!(!cache.exists());
    super::publish_directory(&cache, dir.path(), &[old.clone(), sibling.clone()]).unwrap();
    super::retain_inventory(&cache, &live).unwrap();
    assert!(read_interface(&cache, &old.module).is_none());
    assert!(read_manifest(&cache, &old.module).is_none());
    assert_eq!(read_manifest(&cache, &sibling.module), sibling.manifest);
    assert_eq!(
        read_all_interfaces(&cache),
        vec![(sibling.module, sibling.interface)]
    );
    let db = super::open_read_only(&cache).unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM directory_members", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 1);
}
