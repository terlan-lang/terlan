use super::*;
use crate::support::test_fs;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};

/// Creates a unique temporary watcher test directory.
///
/// Inputs:
/// - `name`: readable test stem.
///
/// Output:
/// - Path to a not-yet-existing directory under the system temp directory.
///
/// Transformation:
/// - Delegates to the shared test filesystem helper with the serve-watch
///   namespace.
fn temp_dir(name: &str) -> PathBuf {
    test_fs::temp_path("serve_watch", name)
}

/// Writes a minimal package fixture for watcher tests.
///
/// Inputs:
/// - `web_root`: target package root.
///
/// Output:
/// - Filesystem fixture with a nested JavaScript asset.
///
/// Transformation:
/// - Creates enough package content for deterministic snapshot hashing without
///   depending on the browser build pipeline.
fn write_watched_package(web_root: &Path) {
    fs::create_dir_all(web_root.join("assets/js/modules")).expect("create package dirs");
    fs::write(web_root.join("index.html"), "<!doctype html>\n").expect("write index");
    fs::write(
        web_root.join("assets/js/modules/app.js"),
        "export const value = 1;\n",
    )
    .expect("write js asset");
}

#[test]
fn reload_watch_backend_uses_notify() {
    let backend = ReloadWatchBackend::selected();

    assert_eq!(backend, ReloadWatchBackend::Notify);
    assert_eq!(backend.name(), "notify");
    assert!(backend.policy().contains("notify"));
    assert!(backend.policy().contains("_build/web"));
}

#[test]
fn should_reload_for_event_accepts_artifact_changes() {
    use notify::event::{AccessKind, CreateKind, DataChange, ModifyKind};
    use notify::{Event, EventKind};

    let dir = temp_dir("event_changes");
    let web_root = dir.join("web");
    write_watched_package(&web_root);

    assert!(should_reload_for_event(&Event::new(EventKind::Modify(
        ModifyKind::Data(DataChange::Content)
    ))));
    assert!(should_reload_for_event(&Event::new(EventKind::Create(
        CreateKind::File
    ))));
    assert!(!should_reload_for_event(&Event::new(EventKind::Access(
        AccessKind::Read
    ))));
    fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn compiler_reload_inputs_cover_source_package_and_generated_bindings() {
    let handler = PathBuf::from("src/app/Handler.terl");
    let sources = BTreeSet::from([handler.clone()]);

    assert!(is_compiler_reload_input(&handler, &sources));
    assert!(is_compiler_reload_input(
        Path::new("src/app/Dependency.terl"),
        &sources
    ));
    assert!(is_compiler_reload_input(Path::new("terlan.toml"), &sources));
    assert!(is_compiler_reload_input(
        Path::new("generated/opencv.binding.json"),
        &sources
    ));
    assert!(!is_compiler_reload_input(
        Path::new("templates/page.html"),
        &sources
    ));
    assert!(!is_compiler_reload_input(
        Path::new("styles/app.css"),
        &sources
    ));
}

#[test]
fn broadcast_reload_removes_disconnected_subscribers() {
    let hub = Arc::new(Mutex::new(Vec::new()));
    let (connected_tx, connected_rx) = mpsc::channel();
    let (dropped_tx, dropped_rx) = mpsc::channel::<u64>();
    drop(dropped_rx);
    hub.lock().expect("hub").push(connected_tx);
    hub.lock().expect("hub").push(dropped_tx);

    broadcast_reload(&hub, 7);

    assert_eq!(connected_rx.try_recv().expect("reload event"), 7);
    assert_eq!(hub.lock().expect("hub").len(), 1);
}

#[test]
fn quota_exhaustion_preserves_recursive_and_external_input_changes() {
    let dir = temp_dir("watch_quota");
    let root = dir.join("web");
    write_watched_package(&root);
    let source = dir.join("external.terl");
    fs::write(&source, "first").unwrap();
    let paths = [
        (root.clone(), RecursiveMode::Recursive),
        (source.clone(), RecursiveMode::NonRecursive),
    ];
    let (tx, rx) = mpsc::channel();
    let watcher = recover_watch_limit(
        Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch)),
        &paths,
        tx,
        Duration::from_millis(10),
    )
    .unwrap();
    let script = root.join("assets/js/modules/app.js");
    fs::write(&script, "export const value = 2;\n").unwrap();
    fs::write(&source, "other").unwrap();
    let mut pending = BTreeSet::from([script, source]);
    let start = std::time::Instant::now();
    while !pending.is_empty() {
        let remaining = Duration::from_secs(8).saturating_sub(start.elapsed());
        let event = rx.recv_timeout(remaining).unwrap().unwrap();
        if should_reload_for_event(&event) {
            for path in event.paths {
                pending.remove(&path);
            }
        }
    }
    drop(watcher);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn watcher_registration_does_not_hide_unrelated_failures() {
    let (tx, _) = mpsc::channel();
    let result = recover_watch_limit(
        Err(notify::Error::new(notify::ErrorKind::PathNotFound)),
        &[],
        tx,
        Duration::ZERO,
    );
    assert!(matches!(result,Err(error) if matches!(error.kind, notify::ErrorKind::PathNotFound)));
}
