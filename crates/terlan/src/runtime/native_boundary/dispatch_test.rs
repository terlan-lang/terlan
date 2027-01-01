pub(super) use super::*;
pub(super) use crate::terlan_native_boundary::resource::{ResourceStore, ResourceValue};

#[cfg(test)]
#[path = "dispatch_test/dispatch_fixtures.rs"]
mod dispatch_fixtures;
use dispatch_fixtures::*;
#[cfg(test)]
#[path = "dispatch_test/toml_operations.rs"]
mod toml_operations;
#[cfg(test)]
#[path = "dispatch_test/typed_handle_operations.rs"]
mod typed_handle_operations;

#[test]
fn binary_file_write_roundtrips_exact_octets() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "write_bytes");
    let path = root.join("artifact.bin");
    let bytes = vec![0, 10, 127, 128, 255];
    assert_eq!(
        dispatch(
            "std.io.file.write_bytes",
            &[
                NativeBoundaryValue::Text(path.to_string_lossy().into_owned()),
                NativeBoundaryValue::Bytes(bytes.clone()),
            ],
        ),
        Ok(NativeBoundaryValue::Unit)
    );
    assert_eq!(
        std::fs::read(path).expect("read binary file artifact"),
        bytes
    );
}

#[test]
fn directory_recursive_exclusions_prune_exact_basenames() {
    let root = crate::support::test_fs::temp_dir(
        "native_boundary_dispatch",
        "directory_recursive_exclusions",
    );
    let kept = root.join("kept");
    let ignored = root.join("cache");
    std::fs::create_dir_all(&kept).expect("create kept directory");
    std::fs::create_dir_all(&ignored).expect("create ignored directory");
    std::fs::write(kept.join("a.py"), "kept").expect("write kept file");
    std::fs::write(ignored.join("b.py"), "ignored").expect("write ignored file");

    let value = dispatch(
        "std.io.directory.files_recursive_excluding",
        &[
            NativeBoundaryValue::Text(root.to_string_lossy().into_owned()),
            NativeBoundaryValue::List(vec![NativeBoundaryValue::Text("cache".to_string())]),
        ],
    )
    .expect("dispatch exclusion-aware traversal");
    let NativeBoundaryValue::List(files) = value else {
        panic!("expected file list, found {value:?}");
    };
    assert_eq!(files.len(), 1);
    assert!(matches!(
        &files[0],
        NativeBoundaryValue::Text(path) if path.ends_with("/kept/a.py")
    ));
}

#[cfg(unix)]
#[test]
fn executable_file_operations_preserve_contents_and_other_mode_bits() {
    use std::os::unix::fs::PermissionsExt;

    let root =
        crate::support::test_fs::temp_dir("native_boundary_dispatch", "file_executable_mode");
    let path = root.join("tool");
    std::fs::write(&path, "unchanged").expect("write executable fixture");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640))
        .expect("set initial permissions");
    let argument = NativeBoundaryValue::Text(path.to_string_lossy().into_owned());

    assert_eq!(
        dispatch(
            "std.io.file.set_executable",
            &[argument.clone(), NativeBoundaryValue::Bool(true)],
        ),
        Ok(NativeBoundaryValue::Unit)
    );
    assert_eq!(
        dispatch("std.io.file.is_executable", std::slice::from_ref(&argument)),
        Ok(NativeBoundaryValue::Bool(true))
    );
    assert_eq!(
        std::fs::metadata(&path)
            .expect("read enabled permissions")
            .permissions()
            .mode()
            & 0o777,
        0o751
    );
    assert_eq!(
        dispatch(
            "std.io.file.set_executable",
            &[argument.clone(), NativeBoundaryValue::Bool(false)],
        ),
        Ok(NativeBoundaryValue::Unit)
    );
    assert_eq!(
        dispatch("std.io.file.is_executable", &[argument]),
        Ok(NativeBoundaryValue::Bool(false))
    );
    assert_eq!(
        std::fs::metadata(&path)
            .expect("read disabled permissions")
            .permissions()
            .mode()
            & 0o777,
        0o640
    );
    assert_eq!(
        std::fs::read_to_string(path).expect("read fixture"),
        "unchanged"
    );
}

#[test]
fn file_size_reads_metadata_and_rejects_directories() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "file_size");
    let file = root.join("value.bin");
    std::fs::write(&file, [1_u8, 2, 3]).expect("write size fixture");
    assert_eq!(
        dispatch(
            "std.io.file.size",
            &[NativeBoundaryValue::Text(
                file.to_string_lossy().into_owned()
            )],
        ),
        Ok(NativeBoundaryValue::Int(3))
    );
    let error = dispatch(
        "std.io.file.size",
        &[NativeBoundaryValue::Text(
            root.to_string_lossy().into_owned(),
        )],
    )
    .expect_err("directory is not a file");
    assert_eq!(error.code(), "file.invalid_path");
}

#[test]
fn file_timestamps_roundtrip_without_rewriting_contents() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "file_timestamps");
    let file = root.join("value.txt");
    std::fs::write(&file, "unchanged").expect("write timestamp fixture");
    let path = file.to_string_lossy().into_owned();
    let accessed = 1_700_000_000_000_000_000_i64;
    let modified = 1_700_000_001_000_000_000_i64;
    assert_eq!(
        dispatch(
            "std.io.file.set_timestamps",
            &[
                NativeBoundaryValue::Text(path.clone()),
                NativeBoundaryValue::Int(accessed),
                NativeBoundaryValue::Int(modified),
            ],
        ),
        Ok(NativeBoundaryValue::Unit)
    );
    assert_eq!(
        dispatch("std.io.file.timestamps", &[NativeBoundaryValue::Text(path)],),
        Ok(NativeBoundaryValue::Record {
            name: "FileTimestamps".to_string(),
            fields: vec![
                (
                    "accessed_unix_ns".to_string(),
                    NativeBoundaryValue::Int(accessed),
                ),
                (
                    "modified_unix_ns".to_string(),
                    NativeBoundaryValue::Int(modified),
                ),
            ],
        })
    );
    assert_eq!(
        std::fs::read_to_string(file).expect("read fixture"),
        "unchanged"
    );
}

#[cfg(unix)]
#[test]
fn directory_symbolic_link_is_typed_and_never_replaces_entries() {
    let root =
        crate::support::test_fs::temp_dir("native_boundary_dispatch", "directory_symbolic_link");
    let target = root.join("target");
    let link = root.join("link");
    std::fs::create_dir_all(&target).expect("create symbolic-link target");
    std::fs::write(target.join("value.txt"), "linked").expect("write target value");

    let value = dispatch(
        "std.io.directory.create_symbolic_link",
        &[
            NativeBoundaryValue::Text(target.to_string_lossy().into_owned()),
            NativeBoundaryValue::Text(link.to_string_lossy().into_owned()),
        ],
    )
    .expect("dispatch directory symbolic link");
    assert_eq!(value, NativeBoundaryValue::Unit);
    assert_eq!(
        std::fs::read_to_string(link.join("value.txt")).expect("read linked value"),
        "linked"
    );

    let error = dispatch(
        "std.io.directory.create_symbolic_link",
        &[
            NativeBoundaryValue::Text(target.to_string_lossy().into_owned()),
            NativeBoundaryValue::Text(link.to_string_lossy().into_owned()),
        ],
    )
    .expect_err("existing symbolic-link entry must not be replaced");
    assert_eq!(error.code(), "directory.invalid_path");
}

#[test]
fn bounded_file_reads_dispatch_text_bytes_and_typed_limits() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "bounded_reads");
    let path = root.join("value.bin");
    std::fs::write(&path, [65_u8, 0, 255]).expect("write bounded read fixture");
    let path = NativeBoundaryValue::Text(path.to_string_lossy().into_owned());

    assert_eq!(
        dispatch(
            "std.io.file.read_bytes_bounded",
            &[path.clone(), NativeBoundaryValue::Int(3)],
        ),
        Ok(NativeBoundaryValue::Bytes(vec![65, 0, 255]))
    );
    assert_eq!(
        dispatch(
            "std.io.file.read_text_bounded",
            &[path.clone(), NativeBoundaryValue::Int(3)],
        )
        .expect_err("non-UTF-8 text must fail")
        .code(),
        "file.invalid_path"
    );
    assert_eq!(
        dispatch(
            "std.io.file.read_bytes_bounded",
            &[path, NativeBoundaryValue::Int(2)],
        )
        .expect_err("oversized read must fail")
        .code(),
        "file.limit_exceeded"
    );
}

fn text_write_plan(path: &std::path::Path, contents: &str) -> NativeBoundaryValue {
    NativeBoundaryValue::Record {
        name: "TextWritePlan".to_string(),
        fields: vec![
            (
                "path".to_string(),
                NativeBoundaryValue::Text(path.to_string_lossy().into_owned()),
            ),
            (
                "contents".to_string(),
                NativeBoundaryValue::Text(contents.to_string()),
            ),
        ],
    }
}

fn bytes_write_plan(path: &std::path::Path, contents: &[u8]) -> NativeBoundaryValue {
    NativeBoundaryValue::Record {
        name: "BytesWritePlan".to_string(),
        fields: vec![
            (
                "path".to_string(),
                NativeBoundaryValue::Text(path.to_string_lossy().into_owned()),
            ),
            (
                "contents".to_string(),
                NativeBoundaryValue::Bytes(contents.to_vec()),
            ),
        ],
    }
}

#[test]
fn batch_text_writes_create_parents_and_preserve_exact_utf8() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "batch_text_writes");
    let first = root.join("nested/first.txt");
    let second = root.join("second.json");
    dispatch(
        "std.io.file.write_text_many",
        &[NativeBoundaryValue::List(vec![
            text_write_plan(&first, "Aé\n"),
            text_write_plan(&second, "{\"value\":2}"),
        ])],
    )
    .expect("publish text batch");
    assert_eq!(
        std::fs::read(&first).expect("read UTF-8 output"),
        "Aé\n".as_bytes()
    );
    assert_eq!(
        std::fs::read_to_string(&second).expect("read JSON output"),
        "{\"value\":2}"
    );
}

#[test]
fn batch_text_writes_prevalidate_destinations_and_rollback_created_tree() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "batch_text_rollback");
    let existing = root.join("existing.txt");
    let untouched = root.join("must-not-exist.txt");
    std::fs::write(&existing, "original").expect("write existing destination");
    let error = dispatch(
        "std.io.file.write_text_many",
        &[NativeBoundaryValue::List(vec![
            text_write_plan(&untouched, "new"),
            text_write_plan(&existing, "replacement"),
        ])],
    )
    .expect_err("existing destination must reject the complete batch");
    assert_eq!(error.code(), "file.invalid_path");
    assert!(!untouched.exists());
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "original");

    let published = root.join("created/first.txt");
    let blocked_parent = root.join("blocked");
    std::fs::write(&blocked_parent, "not a directory").expect("write blocking parent");
    let blocked = blocked_parent.join("second.txt");
    let error = dispatch(
        "std.io.file.write_text_many",
        &[NativeBoundaryValue::List(vec![
            text_write_plan(&published, "first"),
            text_write_plan(&blocked, "second"),
        ])],
    )
    .expect_err("later parent failure must roll back earlier publications");
    assert!(matches!(error.code(), "file.not_found" | "file.unknown"));
    assert!(!published.exists());
    assert!(!root.join("created").exists());
}

#[test]
fn batch_text_writes_reject_lexically_aliased_destinations() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "batch_text_alias");
    let direct = root.join("same.txt");
    let alias = root.join("nested/../same.txt");
    let error = dispatch(
        "std.io.file.write_text_many",
        &[NativeBoundaryValue::List(vec![
            text_write_plan(&direct, "first"),
            text_write_plan(&alias, "second"),
        ])],
    )
    .expect_err("aliased destinations must be rejected before writing");
    assert_eq!(error.code(), "file.invalid_path");
    assert!(!direct.exists());
}

#[test]
fn batch_byte_writes_preserve_octets_and_rollback_created_tree() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "batch_byte_writes");
    let first = root.join("created/report.csv");
    let second = root.join("artifact.bin");
    dispatch(
        "std.io.file.write_bytes_many",
        &[NativeBoundaryValue::List(vec![
            bytes_write_plan(&first, "symbol,price\nSPY,é\n".as_bytes()),
            bytes_write_plan(&second, &[0, 127, 128, 255]),
        ])],
    )
    .expect("publish byte batch");
    assert_eq!(
        std::fs::read(&first).unwrap(),
        "symbol,price\nSPY,é\n".as_bytes()
    );
    assert_eq!(std::fs::read(&second).unwrap(), [0, 127, 128, 255]);

    let rolled_back = root.join("rollback/first.bin");
    let blocked_parent = root.join("blocked");
    std::fs::write(&blocked_parent, b"not a directory").expect("blocking parent");
    let error = dispatch(
        "std.io.file.write_bytes_many",
        &[NativeBoundaryValue::List(vec![
            bytes_write_plan(&rolled_back, &[1, 2, 3]),
            bytes_write_plan(&blocked_parent.join("second.bin"), &[4, 5, 6]),
        ])],
    )
    .expect_err("later byte failure must roll back the complete batch");
    assert!(matches!(error.code(), "file.not_found" | "file.unknown"));
    assert!(!rolled_back.exists());
    assert!(!root.join("rollback").exists());
}

#[test]
fn batch_writes_create_relative_ancestors_and_roll_back_only_created_paths() {
    let scratch = crate::support::test_fs::temp_dir("native_boundary_dispatch", "relative_batch");
    let relative_name = format!(
        ".terlan-relative-batch-{}-{}",
        std::process::id(),
        scratch.file_name().unwrap().to_string_lossy()
    );
    let working_directory = std::env::current_dir().unwrap();
    let absolute_root = working_directory.parent().unwrap().join(&relative_name);
    let root = std::path::Path::new("..").join(&relative_name);
    assert!(!absolute_root.exists());
    assert!(!root.exists());
    let first = root.join("nested/report.txt");
    dispatch(
        "std.io.file.write_text_many",
        &[NativeBoundaryValue::List(vec![text_write_plan(
            &first, "report",
        )])],
    )
    .expect("create relative ancestors for text");
    let second = root.join("bytes/data.bin");
    dispatch(
        "std.io.file.write_bytes_many",
        &[NativeBoundaryValue::List(vec![bytes_write_plan(
            &second,
            &[0, 255],
        )])],
    )
    .expect("create relative ancestors for bytes");
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "report");
    assert_eq!(std::fs::read(&second).unwrap(), [0, 255]);
    std::fs::remove_dir_all(&root).unwrap();
    assert!(!absolute_root.exists());

    let blocked = scratch.join("blocked");
    std::fs::write(&blocked, b"not a directory").unwrap();
    dispatch(
        "std.io.file.write_bytes_many",
        &[NativeBoundaryValue::List(vec![
            bytes_write_plan(&first, &[1]),
            bytes_write_plan(&blocked.join("report.bin"), &[2]),
        ])],
    )
    .expect_err("later failure must roll back relative ancestors");
    assert!(!root.exists());
    assert_eq!(std::fs::read(&blocked).unwrap(), b"not a directory");
    assert!(std::env::current_dir().unwrap().is_dir());
}

#[test]
fn batch_byte_writes_reject_duplicate_destinations_before_writing() {
    let root =
        crate::support::test_fs::temp_dir("native_boundary_dispatch", "batch_byte_duplicate");
    let path = root.join("same.bin");
    let error = dispatch(
        "std.io.file.write_bytes_many",
        &[NativeBoundaryValue::List(vec![
            bytes_write_plan(&path, &[1]),
            bytes_write_plan(&path, &[2]),
        ])],
    )
    .expect_err("duplicate byte destinations must reject the batch");
    assert_eq!(error.code(), "file.invalid_path");
    assert!(!path.exists());
}

#[test]
fn directory_text_read_is_sorted_immediate_and_omits_symlinks() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "directory_text_read");
    let nested = root.join("nested");
    std::fs::create_dir_all(&nested).expect("create nested directory");
    std::fs::write(root.join("b.txt"), "second").expect("write second file");
    std::fs::write(root.join("a.txt"), "first").expect("write first file");
    std::fs::write(nested.join("ignored.txt"), "ignored").expect("write nested file");
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("a.txt"), root.join("linked.txt"))
        .expect("create file symlink");

    let value = dispatch(
        "std.io.file.read_text_directory",
        &[NativeBoundaryValue::Text(
            root.to_string_lossy().into_owned(),
        )],
    )
    .expect("dispatch directory text read");
    let NativeBoundaryValue::List(files) = value else {
        panic!("expected file list, found {value:?}");
    };
    assert_eq!(files.len(), 2);
    assert!(matches!(
        &files[..],
        [
            NativeBoundaryValue::Record { fields: first, .. },
            NativeBoundaryValue::Record { fields: second, .. }
        ] if matches!(&first[0].1, NativeBoundaryValue::Text(path) if path.ends_with("/a.txt"))
            && matches!(&second[0].1, NativeBoundaryValue::Text(path) if path.ends_with("/b.txt"))
    ));
}

#[test]
fn recursive_text_read_prunes_exact_directory_names() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "recursive_text_read");
    std::fs::create_dir_all(root.join("kept")).expect("create kept directory");
    std::fs::create_dir_all(root.join("cache")).expect("create cache directory");
    std::fs::write(root.join("kept/a.rs"), "kept").expect("write kept source");
    std::fs::write(root.join("cache/b.rs"), "ignored").expect("write ignored source");
    let value = dispatch(
        "std.io.file.read_text_tree_excluding",
        &[
            NativeBoundaryValue::Text(root.to_string_lossy().into_owned()),
            NativeBoundaryValue::List(vec![NativeBoundaryValue::Text("cache".to_string())]),
        ],
    )
    .expect("dispatch recursive text read");
    let NativeBoundaryValue::List(files) = value else {
        panic!("expected file list, found {value:?}");
    };
    assert!(matches!(
        &files[..],
        [NativeBoundaryValue::Record { fields, .. }]
            if matches!(&fields[0].1, NativeBoundaryValue::Text(path) if path.ends_with("/kept/a.rs"))
    ));
}

#[test]
fn recursive_text_read_filters_suffixes_before_decoding() {
    let root = crate::support::test_fs::temp_dir("native_boundary_dispatch", "matching_text_read");
    std::fs::write(root.join("source.terl"), "module source.").expect("write source");
    std::fs::write(root.join("binary.dat"), [0xff, 0xfe]).expect("write non-UTF-8 file");
    std::fs::write(root.join("ignoredTest.terl"), [0xff, 0xfe])
        .expect("write excluded non-UTF-8 source");
    let value = dispatch(
        "std.io.file.read_text_tree_matching",
        &[
            NativeBoundaryValue::Text(root.to_string_lossy().into_owned()),
            NativeBoundaryValue::List(Vec::new()),
            NativeBoundaryValue::List(vec![NativeBoundaryValue::Text(".terl".to_string())]),
            NativeBoundaryValue::List(vec![NativeBoundaryValue::Text("Test.terl".to_string())]),
            NativeBoundaryValue::Int(0),
            NativeBoundaryValue::Int(16),
        ],
    )
    .expect("dispatch suffix-filtered recursive text read");
    let NativeBoundaryValue::List(files) = value else {
        panic!("expected file list, found {value:?}");
    };
    assert!(matches!(
        &files[..],
        [NativeBoundaryValue::Record { fields, .. }]
            if matches!(&fields[0].1, NativeBoundaryValue::Text(path) if path.ends_with("/source.terl"))
    ));

    std::fs::write(root.join("later.terl"), "module later.").expect("write later source");
    let page = dispatch(
        "std.io.file.read_text_tree_matching",
        &[
            NativeBoundaryValue::Text(root.to_string_lossy().into_owned()),
            NativeBoundaryValue::List(Vec::new()),
            NativeBoundaryValue::List(vec![NativeBoundaryValue::Text(".terl".to_string())]),
            NativeBoundaryValue::List(vec![NativeBoundaryValue::Text("Test.terl".to_string())]),
            NativeBoundaryValue::Int(1),
            NativeBoundaryValue::Int(1),
        ],
    )
    .expect("dispatch second suffix-filtered page");
    assert!(matches!(
        page,
        NativeBoundaryValue::List(files)
            if matches!(&files[..], [NativeBoundaryValue::Record { fields, .. }]
                if matches!(&fields[0].1, NativeBoundaryValue::Text(path) if path.ends_with("/source.terl")))
    ));
}
