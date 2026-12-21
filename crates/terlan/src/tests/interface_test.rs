use super::*;

/// Verifies `interface` publishes cached summaries and reports stable errors for
/// invalid interface-generation inputs.
///
/// Inputs:
/// - A temporary `.terl` module with module docs, type aliases, an opaque type,
///   a public function signature, and a trait declaration.
/// - Empty arguments, an unparsable source file, a blocked output directory,
///   and a conflicting output file path.
///
/// Output:
/// - Test success when interface generation writes the expected cached
///   content, usage errors return exit code `2`, and read/write/parse failures
///   return exit code `1`.
///
/// Transformation:
/// - Runs the interface command against success and error fixtures, then
///   inspects the emitted interface text and exit codes.
#[test]
fn run_interface_success_and_error_paths() {
    let dir = make_temp_dir("interface_paths");
    let success_dir = dir.join("success");
    fs::create_dir_all(&success_dir).expect("create success dir");
    let interface_path = success_dir.join("fixture.terl");
    fs::write(
        &interface_path,
        "//! Cache contract source.\nmodule cache_contract.\nimport std.core.Result.{Err, Result}.\n\n/// User ID alias.\npub type UserId = Int.\n\n/// User ID box alias.\npub type UserBox[T] = {Atom[\"box\"], T}.\n\n/// Cache handle.\npub opaque type Cache.\n\n/// Reads a value from the cache.\npub type CacheContractMissing.\npub get(cache: Cache, key: Int): Result[Int, CacheContractMissing] -> Err(CacheContractMissing).\n\n/// Trait for logging values.\npub trait Logger[A] {\n    log(value: A): String.\n}.\n",
    )
    .expect("write interface fixture");
    let path = interface_path.to_string_lossy().to_string();
    let out_dir = dir.join("out");
    let exit = commands::interface::run(
        std::slice::from_ref(&path),
        &CliState {
            out_dir: out_dir.clone(),
            ..Default::default()
        },
    );
    assert_eq!(exit, ExitCode::SUCCESS);
    let emitted = commands::interface_cache::read_interface(&out_dir, "cache_contract")
        .expect("read cached interface");
    let emitted_deps = commands::interface_cache::read_manifest(&out_dir, "cache_contract")
        .expect("read cached dependencies");
    assert!(emitted.contains("//! Cache contract source."));
    assert!(emitted.contains("/// User ID alias."));
    assert!(emitted.contains("pub type UserId =\n    Int."));
    assert!(emitted.contains("/// User ID box alias."));
    assert!(emitted.contains("pub type UserBox[T] =\n    {Atom[\"box\"], T}."));
    assert!(emitted.contains("/// Cache handle."));
    assert!(emitted.contains("/// Reads a value from the cache."));
    assert!(emitted.contains("pub opaque type Cache."));
    assert!(emitted
        .contains("pub get(cache: Cache, key: Int): std.core.Result[Int, CacheContractMissing]."));
    assert!(emitted.contains("/// Trait for logging values."));
    assert!(emitted.contains("pub trait Logger[A]"));
    assert!(emitted.contains("log(value: A): String."));
    assert_eq!(emitted_deps.module, "cache_contract");
    assert_eq!(
        emitted_deps.syntax_contract_identity.schema,
        "terlan-syntax-contract-v1"
    );
    assert_eq!(emitted_deps.dependencies.len(), 1);
    assert_eq!(emitted_deps.dependencies[0].0, "std.core.Result");

    let exit = commands::interface::run(&[], &CliState::default());
    assert_eq!(exit, ExitCode::from(2));

    let bad_dir = dir.join("bad_parse");
    fs::create_dir_all(&bad_dir).expect("create bad dir");
    let bad_parse = fixture(&bad_dir, "module broken\n");
    let exit = commands::interface::run(&[bad_parse], &CliState::default());
    assert_eq!(exit, ExitCode::from(1));

    let blocked_dir = dir.join("blocked_interface_out");
    fs::write(&blocked_dir, "not-a-dir").expect("write blocked out");
    let exit = commands::interface::run(
        std::slice::from_ref(&path),
        &CliState {
            out_dir: blocked_dir,
            ..Default::default()
        },
    );
    assert_eq!(exit, ExitCode::from(1));

    let out_dir = dir.join("write_fail");
    fs::create_dir_all(&out_dir).expect("create out");
    fs::create_dir_all(out_dir.join("interfaces.typi")).expect("create conflicting target");
    let exit = commands::interface::run(
        &[path],
        &CliState {
            out_dir,
            incremental: true,
            ..Default::default()
        },
    );
    assert_eq!(exit, ExitCode::from(1));
}

/// Verifies `interface` can summarize implementation source files.
///
/// Inputs:
/// - A `.terl` source module containing public implementations.
///
/// Output:
/// - Test passes when public signatures and dependency metadata are emitted.
///
/// Transformation:
/// - Exercises the stdlib regeneration path now that the removed `emit`
///   command is no longer available.
#[test]
fn run_interface_accepts_source_modules() {
    let dir = make_temp_dir("interface_source_module");
    let source_dir = dir.join("src");
    fs::create_dir_all(&source_dir).expect("create source dir");
    let source = fixture(
        &source_dir,
        "//! Source interface.\nmodule source_contract.\n\n/// Box alias.\npub type Boxed[T] = {Atom[\"box\"], T}.\n\n/// Adds two ints.\npub add(left: Int, right: Int): Int ->\n    left + right.\n",
    );
    let out_dir = dir.join("out");

    let exit = commands::interface::run(
        &[source],
        &CliState {
            out_dir: out_dir.clone(),
            ..Default::default()
        },
    );

    assert_eq!(exit, ExitCode::SUCCESS);
    let emitted = commands::interface_cache::read_interface(&out_dir, "source_contract")
        .expect("read cached interface");
    let emitted_deps = commands::interface_cache::read_manifest(&out_dir, "source_contract")
        .expect("read cached dependencies");
    assert!(emitted.contains("//! Source interface."));
    assert!(emitted.contains("pub type Boxed[T] =\n    {Atom[\"box\"], T}."));
    assert!(emitted.contains("pub add(left: Int, right: Int): Int."));
    assert_eq!(emitted_deps.module, "source_contract");
    assert!(emitted_deps.dependencies.is_empty());
}

/// Verifies batch interface generation resolves dependencies from the complete
/// generated source set rather than output order.
#[test]
fn run_interface_batch_hashes_generated_dependencies() {
    let dir = make_temp_dir("interface_batch_dependencies");
    let provider_dir = dir.join("provider");
    let consumer_dir = dir.join("consumer");
    fs::create_dir_all(&provider_dir).expect("create provider dir");
    fs::create_dir_all(&consumer_dir).expect("create consumer dir");
    let provider = fixture(
        &provider_dir,
        "module batch.Provider.\n\npub type Value = Int.\n\npub value(): Value -> 1.\n",
    );
    let consumer = fixture(
        &consumer_dir,
        "module batch.Consumer.\n\nimport batch.Provider.{value}.\nimport batch.Provider.{Value}.\n\npub consume(): Value -> value().\n",
    );
    let out_dir = dir.join("out");

    let exit = commands::interface::run(
        &[consumer, provider],
        &CliState {
            out_dir: out_dir.clone(),
            ..Default::default()
        },
    );

    assert_eq!(exit, ExitCode::SUCCESS);
    let deps = commands::interface_cache::read_manifest(&out_dir, "batch.Consumer")
        .expect("read batch consumer dependencies");
    assert_eq!(deps.dependencies.len(), 1);
    assert_eq!(deps.dependencies[0].0, "batch.Provider");
    let summary = commands::interface_cache::read_interface(&out_dir, "batch.Consumer")
        .expect("read batch consumer summary");
    assert!(summary.contains("pub consume(): batch.Provider.Value."));
    assert!(!summary.contains("pub consume(): Value."));
}

/// Verifies batch interface generation rejects duplicate module identities.
#[test]
fn run_interface_batch_rejects_duplicate_modules() {
    let dir = make_temp_dir("interface_batch_duplicate_modules");
    let first_dir = dir.join("first");
    let second_dir = dir.join("second");
    fs::create_dir_all(&first_dir).expect("create first dir");
    fs::create_dir_all(&second_dir).expect("create second dir");
    let first = fixture(
        &first_dir,
        "module duplicate.Module.\n\npub one(): Int -> 1.\n",
    );
    let second = fixture(
        &second_dir,
        "module duplicate.Module.\n\npub two(): Int -> 2.\n",
    );

    let exit = commands::interface::run(&[first, second], &CliState::default());

    assert_eq!(exit, ExitCode::from(1));
}
