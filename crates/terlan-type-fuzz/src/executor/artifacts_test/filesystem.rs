use super::*;

#[test]
fn every_case_artifact_publish_failure_is_attributed() {
    let case = generate(0, &test_options(5), "test");
    let entry = case.entry_source();
    for name in [
        PROJECT_MANIFEST_FILE,
        PROJECT_SOURCE_ROOT_MARKER,
        entry.as_str(),
        "replay.terl",
        "case.toml",
        "expected.json",
        "timings.json",
    ] {
        let root = tempfile::tempdir().expect("temporary fuzz root");
        let blocker = temporary_path(&root.path().join(name));
        fs::create_dir_all(blocker.parent().expect("artifact parent")).expect("artifact parent");
        fs::create_dir(&blocker).expect("temporary path blocker");
        let error = write_case(root.path(), &case).expect_err("publish must fail");
        assert!(error.contains("write temporary"), "{name}: {error}");
    }

    let multi_module = generate(17, &test_options(5), "test");
    let root = tempfile::tempdir().expect("temporary fuzz root");
    let support = root.path().join(&multi_module.support_sources[0].path);
    fs::create_dir_all(support.parent().expect("support parent")).expect("support parent");
    fs::create_dir(temporary_path(&support)).expect("support blocker");
    assert!(write_case(root.path(), &multi_module)
        .unwrap_err()
        .contains("write temporary"));

    let root = tempfile::tempdir().expect("temporary fuzz root");
    fs::write(root.path().join("src"), "source root blocker").expect("source root blocker");
    assert!(write_case(root.path(), &multi_module)
        .unwrap_err()
        .contains("create case source root"));

    let root = tempfile::tempdir().expect("temporary fuzz root");
    fs::create_dir(root.path().join("src")).expect("source root");
    fs::write(root.path().join("src/type_fuzz"), "directory blocker")
        .expect("support directory blocker");
    assert!(write_case(root.path(), &multi_module)
        .unwrap_err()
        .contains("create support source directory"));
}

#[cfg(unix)]
#[test]
fn every_observation_artifact_publish_failure_is_attributed() {
    let mut options = test_options(5);
    options.oracle = Oracle::Check;
    let case = generate(0, &options, "test");
    for name in [
        "observed.json",
        "diagnostics.json",
        "timings.json",
        "resources.json",
    ] {
        let root = tempfile::tempdir().expect("temporary fuzz root");
        write_case(root.path(), &case).expect("case artifacts");
        let blocker = temporary_path(&root.path().join(name));
        fs::create_dir(&blocker).expect("temporary path blocker");
        let error = run_and_record(root.path(), &case, Path::new("/bin/true"))
            .expect_err("publish must fail");
        assert!(error.contains("write temporary"), "{name}: {error}");
    }

    let root = tempfile::tempdir().expect("temporary fuzz root");
    write_case(root.path(), &case).expect("case artifacts");
    let error = run_and_record(root.path(), &case, Path::new("missing-compiler"))
        .expect_err("missing compiler must fail");
    assert!(error.contains("infrastructure_error"), "{error}");
}

#[cfg(unix)]
#[test]
fn run_and_replay_attribute_nested_failures() {
    let root = tempfile::tempdir().expect("temporary fuzz root");
    let options = RunOptions {
        cases: 1,
        oracle: Oracle::Check,
        out_dir: root.path().join("failing"),
        ..RunOptions::default()
    };
    assert!(generate_run(&options, Path::new("/bin/false"), "test")
        .unwrap_err()
        .contains("ended as failed"));

    let case = generate(0, &test_options(5), "test");
    write_case(root.path(), &case).expect("case artifacts");
    fs::remove_file(root.path().join(case.entry_source())).expect("remove replay source");
    assert!(verify_case(root.path(), &case)
        .unwrap_err()
        .contains("read replay artifact"));
}

#[cfg(unix)]
#[test]
fn native_fixtures_are_confined_executable_and_replay_checked() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().expect("temporary fuzz root");
    let case = generate(20, &test_options(5), "test");
    write_case(root.path(), &case).expect("native fixture artifacts");
    verify_case(root.path(), &case).expect("native fixture replay");
    let fixture = case.fixture.as_ref().expect("fixture");
    let helper = fixture
        .files
        .iter()
        .find(|file| file.executable)
        .expect("helper");
    let helper_path = root.path().join(&helper.path);
    assert_ne!(
        fs::metadata(&helper_path)
            .expect("helper metadata")
            .permissions()
            .mode()
            & 0o111,
        0
    );
    fs::write(&helper_path, "drift").expect("helper drift");
    assert!(verify_case(root.path(), &case)
        .unwrap_err()
        .contains("replay input drifted"));

    write_case(root.path(), &case).expect("restore helper");
    fs::set_permissions(&helper_path, fs::Permissions::from_mode(0o600)).expect("mode drift");
    assert!(verify_case(root.path(), &case)
        .unwrap_err()
        .contains("mode drifted"));
}

#[test]
fn native_fixture_validation_rejects_every_unsafe_binding() {
    let case = generate(20, &test_options(5), "test");
    let fixture = case.fixture.as_ref().expect("fixture");
    let support = GeneratedSource {
        path: PathBuf::from("src/Support.terl"),
        source: "module Support.\n".into(),
    };
    validate_fixture(Some(fixture), std::slice::from_ref(&support)).expect("distinct support path");
    let colliding_support = GeneratedSource {
        path: fixture.files[0].path.clone(),
        source: "module Collision.\n".into(),
    };
    assert!(validate_fixture(Some(fixture), &[colliding_support])
        .unwrap_err()
        .contains("invalid or duplicate"));
    let mut invalid_path = fixture.clone();
    invalid_path.files[0].path = PathBuf::from("../escape");
    assert!(validate_fixture(Some(&invalid_path), &[])
        .unwrap_err()
        .contains("invalid or duplicate"));

    let mut reserved = fixture.clone();
    reserved.files[0].path = PathBuf::from(CASE_SOURCE_FILE);
    assert!(validate_fixture(Some(&reserved), &[])
        .unwrap_err()
        .contains("invalid or duplicate"));

    let mut duplicate_path = fixture.clone();
    duplicate_path.files[1].path = duplicate_path.files[0].path.clone();
    assert!(validate_fixture(Some(&duplicate_path), &[])
        .unwrap_err()
        .contains("invalid or duplicate"));

    let mut invalid_name = fixture.clone();
    invalid_name.environment[0].name = "lowercase".into();
    assert!(validate_fixture(Some(&invalid_name), &[])
        .unwrap_err()
        .contains("invalid generated fixture environment"));

    let mut duplicate_name = fixture.clone();
    duplicate_name.environment[1].name = duplicate_name.environment[0].name.clone();
    assert!(validate_fixture(Some(&duplicate_name), &[])
        .unwrap_err()
        .contains("invalid generated fixture environment"));

    let mut non_executable = fixture.clone();
    non_executable.environment[0].executable = non_executable.files[0].path.clone();
    assert!(validate_fixture(Some(&non_executable), &[])
        .unwrap_err()
        .contains("invalid generated fixture environment"));
}

#[cfg(unix)]
#[test]
fn native_fixture_filesystem_failures_are_attributed() {
    let case = generate(20, &test_options(5), "test");
    let fixture = case.fixture.as_ref().expect("fixture");

    let root = tempfile::tempdir().expect("invalid fixture root");
    let mut invalid = case.clone();
    invalid.fixture.as_mut().expect("fixture").files[0].path = PathBuf::from("../escape");
    assert!(write_case(root.path(), &invalid)
        .unwrap_err()
        .contains("invalid or duplicate"));

    let root = tempfile::tempdir().expect("mkdir fixture root");
    fs::write(root.path().join("providers"), "blocker").expect("directory blocker");
    assert!(write_fixture(root.path(), fixture)
        .unwrap_err()
        .contains("create fixture directory"));

    let root = tempfile::tempdir().expect("write fixture root");
    let first = root.path().join(&fixture.files[0].path);
    fs::create_dir_all(first.parent().expect("fixture parent")).expect("fixture parent");
    fs::create_dir(temporary_path(&first)).expect("temporary blocker");
    assert!(write_fixture(root.path(), fixture)
        .unwrap_err()
        .contains("write temporary fuzz artifact"));

    let root = tempfile::tempdir().expect("write-case fixture root");
    let first = root.path().join(&fixture.files[0].path);
    fs::create_dir_all(first.parent().expect("fixture parent")).expect("fixture parent");
    fs::create_dir(temporary_path(&first)).expect("temporary blocker");
    assert!(write_case(root.path(), &case)
        .unwrap_err()
        .contains("write temporary fuzz artifact"));

    let root = tempfile::tempdir().expect("permission fixture root");
    let mut reject_permissions = |_: &Path, _: bool| Err("permission fixture".into());
    assert_eq!(
        write_fixture_with(root.path(), fixture, &mut reject_permissions),
        Err("permission fixture".into())
    );

    let root = tempfile::tempdir().expect("read fixture root");
    write_fixture(root.path(), fixture).expect("fixture files");
    fs::remove_file(root.path().join(&fixture.files[0].path)).expect("remove fixture file");
    assert!(verify_fixture(root.path(), fixture)
        .unwrap_err()
        .contains("read replay fixture"));

    let root = tempfile::tempdir().expect("metadata fixture root");
    write_fixture(root.path(), fixture).expect("fixture files");
    let mut reject_metadata = |_: &Path, _: bool| Err("metadata fixture".into());
    assert_eq!(
        verify_fixture_with(root.path(), fixture, &mut reject_metadata),
        Err("metadata fixture".into())
    );
    assert!(
        verify_executable(&root.path().join("missing-helper"), false)
            .unwrap_err()
            .contains("read fixture permissions")
    );

    let root = tempfile::tempdir().expect("environment fixture root");
    write_case(root.path(), &case).expect("case fixture");
    let helper = &fixture.environment[0].executable;
    fs::remove_file(root.path().join(helper)).expect("remove helper");
    assert!(
        run_and_record(root.path(), &case, Path::new("unused-compiler"))
            .unwrap_err()
            .contains("resolve fixture executable")
    );

    let root = tempfile::tempdir().expect("verify fixture root");
    write_case(root.path(), &case).expect("case fixture");
    let mut invalid = case.clone();
    invalid.fixture.as_mut().expect("fixture").files[0].path = PathBuf::from("../escape");
    assert!(verify_case(root.path(), &invalid)
        .unwrap_err()
        .contains("invalid or duplicate"));
}

#[cfg(unix)]
#[test]
fn batch_fixture_filesystem_failures_are_attributed() {
    let root = tempfile::tempdir().expect("batch root");
    let mut options = test_options(5);
    options.oracle = Oracle::Check;
    options.out_dir = root.path().join("cases");
    let case = generate(20, &options, "test");
    let directory = options.out_dir.join(&case.manifest.case_id);
    write_case(&directory, &case).expect("case fixture");
    let helper = case.fixture.as_ref().expect("fixture").environment[0]
        .executable
        .clone();
    fs::remove_file(directory.join(helper)).expect("remove helper");
    let mut elapsed = || Duration::ZERO;
    assert!(run_batches(
        &options,
        Path::new("unused-compiler"),
        &[(directory, case)],
        &mut elapsed,
    )
    .unwrap_err()
    .contains("resolve fixture executable"));

    for directory_failure in [0, 1] {
        let first_root = tempfile::tempdir().expect("first fixture root");
        let second_root = tempfile::tempdir().expect("second fixture root");
        let first = generate(20, &test_options(5), "test");
        let second = first.clone();
        write_case(first_root.path(), &first).expect("first fixture");
        write_case(second_root.path(), &second).expect("second fixture");
        let helper = &first.fixture.as_ref().expect("fixture").environment[0].executable;
        let failed = if directory_failure == 0 {
            first_root.path().join(helper)
        } else {
            second_root.path().join(helper)
        };
        fs::remove_file(&failed).expect("remove helper");
        fs::create_dir(&failed).expect("directory helper");
        let error = batch_environment(&[
            (first_root.path().to_path_buf(), first),
            (second_root.path().to_path_buf(), second),
        ])
        .expect_err("directory helper must fail");
        assert!(error.contains("read batch helper"));
    }
}

#[test]
fn batch_helpers_must_have_identical_implementations() {
    let first_root = tempfile::tempdir().expect("first fuzz root");
    let second_root = tempfile::tempdir().expect("second fuzz root");
    let first = generate(20, &test_options(5), "test");
    let second = first.clone();
    write_case(first_root.path(), &first).expect("first fixture");
    write_case(second_root.path(), &second).expect("second fixture");
    assert_eq!(
        batch_environment(&[
            (first_root.path().to_path_buf(), first.clone()),
            (second_root.path().to_path_buf(), second.clone()),
        ])
        .expect("identical helper bindings")
        .len(),
        2
    );

    let mut second = second;
    second
        .fixture
        .as_mut()
        .expect("fixture")
        .files
        .iter_mut()
        .find(|file| file.executable)
        .expect("helper")
        .contents
        .push_str("# conflict\n");
    write_case(second_root.path(), &second).expect("second fixture");
    let error = batch_environment(&[
        (first_root.path().to_path_buf(), first),
        (second_root.path().to_path_buf(), second),
    ])
    .expect_err("conflicting helper must fail");
    assert!(error.contains("conflicting fuzz helper environment"));
}

#[test]
fn native_fixture_cases_own_their_compiler_batch() {
    let options = test_options(5);
    let ordinary = generate(0, &options, "test");
    let native = generate(20, &options, "test");
    let pending = vec![
        (PathBuf::from("first"), ordinary.clone()),
        (PathBuf::from("native"), native),
        (PathBuf::from("last"), ordinary),
    ];
    assert_eq!(next_batch(&pending).len(), 1);
    assert_eq!(next_batch(&pending[1..]).len(), 1);
    assert_eq!(next_batch(&pending[2..]).len(), 1);

    let ordinary = generate(0, &options, "test");
    let many = (0..CHECK_BATCH_SIZE + 1)
        .map(|index| (PathBuf::from(index.to_string()), ordinary.clone()))
        .collect::<Vec<_>>();
    assert_eq!(next_batch(&many).len(), CHECK_BATCH_SIZE);
}
