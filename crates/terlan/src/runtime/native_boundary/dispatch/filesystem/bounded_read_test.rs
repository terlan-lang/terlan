use super::*;

#[test]
fn bounded_reads_enforce_exact_limits_and_payload_types() {
    let root = crate::support::test_fs::temp_dir("bounded_read", "exact_limits");
    let path = root.join("value.bin");
    std::fs::write(&path, [65_u8, 0, 255]).expect("write bounded fixture");
    let path = path.to_string_lossy();

    assert_eq!(
        read_bounded_file("std.io.file.read_bytes_bounded", &path, 3),
        Ok(NativeBoundaryValue::Bytes(vec![65, 0, 255]))
    );
    let error = read_bounded_file("std.io.file.read_bytes_bounded", &path, 2)
        .expect_err("oversized file must fail");
    assert_eq!(error.code(), "file.limit_exceeded");
    assert_eq!(error.path(), Some(path.as_ref()));
}

#[test]
fn bounded_text_rejects_invalid_limits_and_utf8() {
    let root = crate::support::test_fs::temp_dir("bounded_read", "invalid_inputs");
    let path = root.join("value.bin");
    std::fs::write(&path, [255_u8]).expect("write invalid UTF-8 fixture");
    let path = path.to_string_lossy();

    assert_eq!(
        read_bounded_file("std.io.file.read_text_bounded", &path, -1)
            .expect_err("negative limit must fail")
            .code(),
        "file.invalid_limit"
    );
    assert_eq!(
        read_bounded_file(
            "std.io.file.read_text_bounded",
            &path,
            (MAXIMUM_BOUNDED_READ_BYTES as i64) + 1,
        )
        .expect_err("unsupported limit must fail")
        .code(),
        "file.invalid_limit"
    );
    assert_eq!(
        read_bounded_file("std.io.file.read_text_bounded", &path, 1)
            .expect_err("invalid UTF-8 must fail")
            .code(),
        "file.invalid_path"
    );
}

#[test]
fn opened_file_identity_survives_path_replacement() {
    let root = crate::support::test_fs::temp_dir("bounded_read", "replacement");
    let path = root.join("value.txt");
    std::fs::write(&path, "original").expect("write original file");
    let opened = std::fs::File::open(&path).expect("open original file");
    let replacement = root.join("replacement.txt");
    std::fs::write(&replacement, "replacement").expect("write replacement file");
    std::fs::rename(&replacement, &path).expect("replace path");

    assert_eq!(
        read_open_file_bounded(
            "std.io.file.read_text_bounded",
            &path.to_string_lossy(),
            opened,
            8,
        ),
        Ok(NativeBoundaryValue::Text("original".to_string()))
    );
}

#[test]
fn bounded_read_rejects_directories_and_unknown_operations() {
    let root = crate::support::test_fs::temp_dir("bounded_read", "wrong_kinds");
    let path = root.to_string_lossy();
    assert_eq!(
        read_bounded_file("std.io.file.read_bytes_bounded", &path, 0)
            .expect_err("directory must fail")
            .code(),
        "file.invalid_path"
    );

    let file = root.join("empty");
    std::fs::write(&file, []).expect("write empty file");
    let opened = std::fs::File::open(&file).expect("open empty file");
    assert_eq!(
        read_open_file_bounded("unknown", &file.to_string_lossy(), opened, 0)
            .expect_err("unknown operation must fail")
            .code(),
        "dispatch.unknown_operation"
    );
}
