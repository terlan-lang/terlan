use super::*;
use std::io::ErrorKind;
use std::path::Path;

fn plan(kind: BatchKind, path: &Path) -> NativeBoundaryValue {
    let contents = match kind {
        BatchKind::Text => NativeBoundaryValue::Text("report".into()),
        BatchKind::Bytes => NativeBoundaryValue::Bytes(vec![0, 255, 1]),
    };
    NativeBoundaryValue::Record {
        name: kind.plan_name().into(),
        fields: vec![
            (
                "path".into(),
                NativeBoundaryValue::Text(path.to_string_lossy().into_owned()),
            ),
            ("contents".into(), contents),
        ],
    }
}

#[test]
fn storage_full_during_the_second_write_rolls_back_both_files() {
    for kind in [BatchKind::Text, BatchKind::Bytes] {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("batch/one");
        let second = root.path().join("batch/nested/two");
        let plans = NativeBoundaryValue::List(vec![plan(kind, &first), plan(kind, &second)]);
        let mut writes = 0;
        let error = write_files_with(&[plans], kind, |file, contents| {
            writes += 1;
            if writes == 1 {
                return file.write_all(contents);
            }
            file.write_all(&contents[..1])?;
            Err(std::io::Error::new(
                ErrorKind::StorageFull,
                "test volume full",
            ))
        })
        .unwrap_err();
        assert_eq!(writes, 2);
        assert_eq!(error.code(), "file.storage_full");
        assert_eq!(error.path(), second.to_str());
        assert!(error.message().contains("test volume full"));
        assert!(!root.path().join("batch").exists());
    }
}

#[test]
fn rollback_leaves_a_competing_creators_file_intact() {
    for kind in [BatchKind::Text, BatchKind::Bytes] {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        let plans = NativeBoundaryValue::List(vec![plan(kind, &first), plan(kind, &second)]);
        let error = write_files_with(&[plans], kind, |file, contents| {
            std::fs::write(&second, b"other owner")?;
            file.write_all(contents)
        })
        .unwrap_err();
        assert_eq!(error.path(), second.to_str());
        assert!(!first.exists());
        assert_eq!(std::fs::read(second).unwrap(), b"other owner");
    }
}

#[test]
fn storage_full_has_a_distinct_portable_code() {
    for (kind, code) in [
        (ErrorKind::StorageFull, "file.storage_full"),
        (ErrorKind::PermissionDenied, "file.permission_denied"),
        (ErrorKind::InvalidInput, "file.invalid_path"),
        (ErrorKind::Other, "file.unknown"),
    ] {
        let error = dispatch_file_error("std.io.file.write_text", "output", kind.into());
        assert_eq!(error.code(), code);
        assert_eq!(error.path(), Some("output"));
    }
}
