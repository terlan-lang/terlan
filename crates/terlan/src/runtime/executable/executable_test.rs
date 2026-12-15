use super::*;
use std::fs;
use std::io::Write;

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let runtime = directory.path().join("app");
    fs::write(&runtime, b"runtime prefix").unwrap();
    let image = directory.path().join("image.tvm");
    fs::write(&image, b"compiled native image").unwrap();
    let asset = directory.path().join("asset");
    fs::write(&asset, "hello 🌍").unwrap();
    append_application(
        &runtime,
        ApplicationEntry::Cli {
            image: "vm/main.tvm".into(),
            function: "app.Main.main".into(),
        },
        &[
            ("vm/main.tvm".into(), image),
            ("assets/hello.txt".into(), asset),
        ],
        vec![],
    )
    .unwrap();
    (directory, runtime)
}

#[test]
fn embedded_application_is_relocatable_and_owns_its_resources() {
    let (source, executable) = fixture();
    let destination = tempfile::tempdir().unwrap();
    let relocated = destination.path().join("renamed app");
    fs::copy(&executable, &relocated).unwrap();
    drop(source);
    let mut application = EmbeddedApplication::open(&relocated).unwrap().unwrap();
    let resources = application.materialize().unwrap();
    assert_eq!(
        fs::read(resources.root().join("vm/main.tvm")).unwrap(),
        b"compiled native image"
    );
    assert_eq!(
        fs::read_to_string(resources.root().join("assets/hello.txt")).unwrap(),
        "hello 🌍"
    );
    let root = resources.root().to_path_buf();
    drop(resources);
    assert!(!root.exists());
}

#[test]
fn damaged_application_is_rejected_before_native_admission() {
    let (_directory, executable) = fixture();
    let mut bytes = fs::read(&executable).unwrap();
    bytes[15] ^= 1;
    fs::write(&executable, &bytes).unwrap();
    assert!(EmbeddedApplication::open(&executable)
        .err()
        .unwrap()
        .contains("application.digest"));
}

#[test]
fn mutation_after_manifest_admission_is_rejected_when_reading_resources() {
    let (_directory, executable) = fixture();
    let mut application = EmbeddedApplication::open(&executable).unwrap().unwrap();
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(&executable)
        .unwrap();
    file.seek(SeekFrom::Start(15)).unwrap();
    file.write_all(b"wrong").unwrap();
    assert!(application
        .materialize()
        .err()
        .unwrap()
        .contains("application.digest"));
}

#[test]
fn invalid_lengths_cannot_allocate_or_read_outside_the_executable() {
    let (_directory, executable) = fixture();
    let original = fs::read(&executable).unwrap();
    for (offset, value) in [(16, u64::MAX), (24, u64::MAX), (24, 0)] {
        let mut bytes = original.clone();
        let start = bytes.len() - FOOTER_LEN as usize + offset;
        bytes[start..start + 8].copy_from_slice(&value.to_le_bytes());
        fs::write(&executable, bytes).unwrap();
        assert!(EmbeddedApplication::open(&executable)
            .err()
            .unwrap()
            .contains("application.bounds"));
    }
}

#[test]
fn resource_paths_cannot_escape_or_use_platform_devices() {
    for path in [
        "",
        "/etc/passwd",
        "../outside",
        "a/../b",
        "a//b",
        "a/./b",
        "C:/outside",
        "a\\b",
        "NUL.txt",
        "assets/COM1",
        "trailing.",
        "trailing ",
    ] {
        assert!(validate_path(path).is_err(), "{path}");
    }
    validate_path("web/static/hello world.js").unwrap();
}

#[test]
fn duplicate_paths_and_missing_entries_reject_package_emission() {
    let directory = tempfile::tempdir().unwrap();
    let image = directory.path().join("input");
    fs::write(&image, b"image").unwrap();
    for sources in [
        vec![
            ("Main.tvm".into(), image.clone()),
            ("main.tvm".into(), image.clone()),
        ],
        vec![("other.tvm".into(), image.clone())],
    ] {
        let executable = directory.path().join("app");
        fs::write(&executable, b"runtime").unwrap();
        assert!(append_application(
            &executable,
            ApplicationEntry::Cli {
                image: "Main.tvm".into(),
                function: "main".into(),
            },
            &sources,
            vec![],
        )
        .is_err());
    }
}

#[test]
fn bare_runtimes_and_packaged_runtimes_are_distinguished() {
    let (directory, executable) = fixture();
    let bare = directory.path().join("runtime");
    fs::write(&bare, [0_u8; 128]).unwrap();
    assert!(!is_application(&bare).unwrap());
    assert!(is_application(&executable).unwrap());
    assert!(EmbeddedApplication::open(&bare).unwrap().is_none());
    assert!(append_application(
        &executable,
        ApplicationEntry::Service {
            web_root: "web".into()
        },
        &[],
        vec![],
    )
    .is_err());
}

fn package_fixture(root: &Path, runtime: &str, resources: &[(String, PathBuf)]) -> PathBuf {
    let executable = root.join(runtime);
    fs::write(&executable, b"bare runtime").unwrap();
    append_application(
        &executable,
        ApplicationEntry::Cli {
            image: resources[0].0.clone(),
            function: "app.Main.main".into(),
        },
        resources,
        vec![],
    )
    .unwrap();
    executable
}

#[test]
fn compressed_application_restores_exact_resources_and_rewinds_incompressible_frames() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut seed = 782345899_u32;
    let random: Vec<_> = (0..150_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    let mut resources = Vec::new();
    for (name, bytes) in [
        ("main.tvm", vec![0x8d; 3_000_001]),
        ("random.bin", random),
        ("empty", vec![]),
        ("second.tvm", vec![0x7c; 200_000]),
    ] {
        let file = root.join(name);
        fs::write(&file, bytes).unwrap();
        resources.push((format!("vm/{name}"), file));
    }
    let executable = package_fixture(root, "app", &resources);
    let duplicate = package_fixture(root, "rebuild", &resources);
    assert_eq!(fs::read(&executable).unwrap(), fs::read(duplicate).unwrap());
    assert!(fs::metadata(&executable).unwrap().len() < 155_000);
    let mut admitted = EmbeddedApplication::open(&executable).unwrap().unwrap();
    let stored = &admitted.manifest.files;
    assert_eq!(stored[0].zstd_decoded_length, Some(3_000_001));
    assert_eq!(stored[1].zstd_decoded_length, None);
    assert_eq!(stored[2].length, 0);
    assert_eq!(stored[3].zstd_decoded_length, Some(200_000));
    let files = admitted.materialize().unwrap();
    for (name, source) in resources {
        assert_eq!(
            fs::read(files.root().join(name)).unwrap(),
            fs::read(source).unwrap()
        );
    }
}

#[test]
fn compressed_resources_check_decoded_digest_size_frame_boundary_and_expansion_budget() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("source");
    fs::write(&image, vec![0x77; 200_000]).unwrap();
    let executable = package_fixture(dir.path(), "app", &[("image.tvm".into(), image)]);
    let mut app = EmbeddedApplication::open(&executable).unwrap().unwrap();
    let data_len = app.manifest.files[0].length;
    for length in [None, Some(199_999), Some(200_001)] {
        app.manifest.files[0].zstd_decoded_length = length;
        assert!(app.materialize().is_err(), "{length:?}");
    }
    for length in [data_len, data_len - 1, MAX_EXPANDED_BYTES + 1, u64::MAX] {
        app.manifest.files[0].zstd_decoded_length = Some(length);
        assert!(validate_manifest(&app.manifest, data_len).is_err());
    }
    app.manifest.files[0].zstd_decoded_length = Some(200_000);
    app.manifest.files[0].length += 1;
    assert!(app
        .materialize()
        .err()
        .unwrap()
        .contains("unclaimed compressed"));
    app.manifest.files[0].length -= 2;
    assert!(app.materialize().is_err());
    app.manifest.files[0].length = data_len;
    app.manifest.files[0].sha256[0] ^= 1;
    assert!(app
        .materialize()
        .err()
        .unwrap()
        .contains("application.digest"));
}

#[test]
fn expansion_allowance_is_shared_by_all_frames() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("image");
    fs::write(&image, vec![1; 70_000]).unwrap();
    let path = package_fixture(
        dir.path(),
        "app",
        &[("a".into(), image.clone()), ("b".into(), image)],
    );
    let mut app = EmbeddedApplication::open(&path).unwrap().unwrap();
    let data_len = app.manifest.files.iter().map(|file| file.length).sum();
    app.manifest.files[0].zstd_decoded_length = Some(MAX_EXPANDED_BYTES - 70_000);
    validate_manifest(&app.manifest, data_len).unwrap();
    app.manifest.files[0].zstd_decoded_length = Some(MAX_EXPANDED_BYTES - 69_999);
    assert!(validate_manifest(&app.manifest, data_len).is_err());
}
