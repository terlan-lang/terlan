use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::test_support::{remove_dir, temp_db_dir};
use crate::runtime::vm::postgres::{VmPostgresDecodedValue, VmPostgresTransaction};
use crate::runtime::vm::postgres_command::VmPostgresCommandClient;
use crate::terlan_native::postgres;

const POSTGRES_COMMAND_PACKAGE_REV: &str = "4204dff8bc255513899faddaddd7edc2bda0adbb";

const LIVE_POSTGRES_SKIP_MESSAGE: &str =
    "skipping live Postgres migration lifecycle: TERLAN_TEST_POSTGRES_URL is not configured";
const CREATE_LIVE_USERS_SQL: &str = include_str!("testdata/20260619123000_create_live_users.sql");
const ADD_LIVE_USER_EMAIL_SQL: &str =
    include_str!("testdata/20260619123100_add_live_user_email.sql");
const FAIL_ATOMICALLY_SQL: &str = include_str!("testdata/20260619123200_fail_atomically.sql");

fn live_postgres_url_or_skip_message(
    url: Result<String, std::env::VarError>,
) -> Result<String, &'static str> {
    url.map_err(|_| LIVE_POSTGRES_SKIP_MESSAGE)
}

#[test]
fn live_postgres_url_reports_stable_skip_message_when_unconfigured() {
    let error = live_postgres_url_or_skip_message(Err(std::env::VarError::NotPresent))
        .expect_err("missing live database URL should skip");

    assert_eq!(error, LIVE_POSTGRES_SKIP_MESSAGE);
}

#[test]
fn run_db_migration_lifecycle_against_live_postgres_when_configured() {
    let database_url =
        match live_postgres_url_or_skip_message(std::env::var("TERLAN_TEST_POSTGRES_URL")) {
            Ok(url) => url,
            Err(message) => {
                println!("{message}");
                return;
            }
        };
    run_db_migration_lifecycle(&database_url);
}

#[test]
#[ignore = "requires a local Docker daemon"]
fn run_db_migration_and_snapshot_lifecycle_against_docker_postgres() {
    let fixture = crate::runtime::vm::postgres::docker_fixture_test::DockerPostgres::start()
        .expect("start Docker Postgres fixture");
    let evidence = run_db_migration_lifecycle(&fixture.url("terlan"));
    write_live_migration_evidence(&evidence);
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LiveMigrationEvidence {
    migration_snapshot_id: String,
    schema_fingerprint: String,
    replay_migration_snapshot_id: String,
    replay_schema_fingerprint: String,
    live_sql_compiler_contract: bool,
    live_sql_parameter_order: bool,
    live_sql_typed_row_decode: bool,
}

fn run_db_migration_lifecycle(database_url: &str) -> LiveMigrationEvidence {
    let root = temp_db_dir("run_db_migration_lifecycle_against_live_postgres_when_configured");
    prepare_package_project(&root);
    let directory = root.join("db/migrations");
    fs::create_dir_all(&directory).expect("create migrations directory");
    fs::write(
        directory.join("20260619123000_create_live_users.sql"),
        CREATE_LIVE_USERS_SQL,
    )
    .expect("write first migration");

    assert_eq!(
        run_db_command("rebuild", database_url, &directory, true),
        ExitCode::SUCCESS
    );
    assert_eq!(
        run_db_command("status", database_url, &directory, false),
        ExitCode::SUCCESS
    );

    fs::write(
        directory.join("20260619123100_add_live_user_email.sql"),
        ADD_LIVE_USER_EMAIL_SQL,
    )
    .expect("write second migration");

    let config = postgres::Config::new(database_url.to_string());
    let mut lock_client =
        VmPostgresCommandClient::connect(&config).expect("connect migration lock owner");
    let lock_transaction = lock_client.begin().expect("begin migration lock owner");
    assert_eq!(
        acquire_test_migration_lock(&mut lock_client, lock_transaction),
        VmPostgresDecodedValue::Bool(true)
    );
    assert_eq!(
        run_db_command("migrate", database_url, &directory, false),
        ExitCode::from(1)
    );
    lock_client
        .finish_transaction(lock_transaction, false)
        .expect("release migration lock owner");

    assert_eq!(
        run_db_command("migrate", database_url, &directory, false),
        ExitCode::SUCCESS
    );
    prove_failed_migration_is_atomic(database_url, &config, &directory);
    assert_eq!(
        run_db_command("status", database_url, &directory, false),
        ExitCode::SUCCESS
    );

    let evidence = run_schema_snapshot_lifecycle(database_url, &config, &directory);
    remove_dir(&root);
    evidence
}

fn prove_failed_migration_is_atomic(
    database_url: &str,
    config: &postgres::Config,
    directory: &std::path::Path,
) {
    let failing_migration = directory.join("20260619123200_fail_atomically.sql");
    fs::write(&failing_migration, FAIL_ATOMICALLY_SQL).expect("write failing migration");
    let failure = db_cli_command(vec![
        "migrate".into(),
        "--database-url".into(),
        database_url.into(),
        directory.display().to_string(),
    ])
    .output()
    .expect("run failing package migration");
    assert!(!failure.status.success(), "invalid migration must fail");
    let stderr = String::from_utf8_lossy(&failure.stderr);
    assert!(
        stderr.contains("missing_table"),
        "original SQL failure was lost: {stderr}"
    );
    assert!(
        !stderr.contains("another command is already in progress"),
        "rollback raced unread results: {stderr}"
    );

    let mut client =
        VmPostgresCommandClient::connect(config).expect("connect after failed migration");
    let transaction = client.begin().expect("begin after failed migration");
    assert_eq!(
        acquire_test_migration_lock(&mut client, transaction),
        VmPostgresDecodedValue::Bool(true)
    );
    client
        .finish_transaction(transaction, false)
        .expect("release post-failure migration lock");
    let relation_row = client
        .query_one(
            "SELECT to_regclass('public.incomplete_migration')::text AS relation;",
            Vec::new(),
        )
        .expect("query failed migration relation")
        .expect("failed migration relation row");
    assert_eq!(
        client
            .decode_dynamic(relation_row, "relation")
            .expect("decode failed migration relation"),
        VmPostgresDecodedValue::Null
    );
    fs::remove_file(failing_migration).expect("remove failing migration");
}

fn run_schema_snapshot_lifecycle(
    database_url: &str,
    config: &postgres::Config,
    directory: &Path,
) -> LiveMigrationEvidence {
    let snapshot_path = directory.join("artifacts/schema.snapshot.json");
    let snapshot_args = vec![
        "snapshot".to_string(),
        "--database-url".to_string(),
        database_url.to_string(),
        "--output".to_string(),
        snapshot_path.display().to_string(),
        directory.display().to_string(),
    ];
    assert_eq!(run_cli(snapshot_args.clone()), ExitCode::SUCCESS);
    let mut check_args = snapshot_args.clone();
    check_args.insert(1, "--check".to_string());
    assert_eq!(run_cli(check_args), ExitCode::SUCCESS);
    let initial = crate::database_schema::DatabaseSchemaSnapshot::load(&snapshot_path)
        .expect("load initial live schema snapshot");

    let (live_sql_compiler_contract, live_sql_parameter_order, live_sql_typed_row_decode) =
        prove_live_sql_contracts(config, &initial);

    let mut client = VmPostgresCommandClient::connect(config).expect("connect for schema drift");
    client
        .batch_execute("ALTER TABLE live_users ADD COLUMN drift_probe boolean;")
        .expect("introduce schema drift");
    let mut drift_args = snapshot_args;
    drift_args.insert(1, "--check".to_string());
    assert_eq!(run_cli(drift_args), ExitCode::from(1));

    assert_eq!(
        run_db_command("rebuild", database_url, directory, true),
        ExitCode::SUCCESS
    );
    let replay_path = directory.join("artifacts/schema.replay.snapshot.json");
    assert_eq!(
        run_cli(vec![
            "snapshot".to_string(),
            "--database-url".to_string(),
            database_url.to_string(),
            "--output".to_string(),
            replay_path.display().to_string(),
            directory.display().to_string(),
        ]),
        ExitCode::SUCCESS
    );
    let replay = crate::database_schema::DatabaseSchemaSnapshot::load(&replay_path)
        .expect("load replayed live schema snapshot");
    assert_eq!(initial.migration_snapshot_id, replay.migration_snapshot_id);
    assert_eq!(initial.schema_fingerprint, replay.schema_fingerprint);

    LiveMigrationEvidence {
        migration_snapshot_id: initial.migration_snapshot_id,
        schema_fingerprint: initial.schema_fingerprint,
        replay_migration_snapshot_id: replay.migration_snapshot_id,
        replay_schema_fingerprint: replay.schema_fingerprint,
        live_sql_compiler_contract,
        live_sql_parameter_order,
        live_sql_typed_row_decode,
    }
}

fn prove_live_sql_contracts(
    config: &postgres::Config,
    snapshot: &crate::database_schema::DatabaseSchemaSnapshot,
) -> (bool, bool, bool) {
    let source = "module live_sql_contract.\n\
pub type Option[T] = Atom[\"none\"] | {Atom[\"some\"], T}.\n\
pub struct LiveUserRow { id: Int, email: Option[Binary] }.\n\
pub find(email: Binary, id: Int): Dynamic ->\n\
    sql[LiveUserRow] {SELECT id, email FROM live_users WHERE email = ${email} AND id = ${id} LIMIT 1}.\n";
    let diagnostics = type_check_live_sql_contract(source, snapshot);
    assert!(
        diagnostics.is_empty(),
        "live SQL diagnostics: {diagnostics:?}"
    );

    let binding = crate::terlan_typeck::sql_forms::bind_sql_parameters(
        "SELECT id, email FROM live_users WHERE email = ${email} AND id = ${id} LIMIT 1",
    )
    .expect("bind live SQL parameters");
    assert_eq!(binding.parameter_count, 2);
    assert!(binding.sql.contains("email = $1 AND id = $2"));

    let mut client = VmPostgresCommandClient::connect(config).expect("connect live SQL proof");
    assert_eq!(
        client
            .execute(
                "INSERT INTO live_users (email) VALUES ($1)",
                vec![crate::terlan_native::json::Json::from_serde(
                    serde_json::json!("typed@example.test"),
                )],
            )
            .expect("insert live SQL proof row"),
        1
    );
    let row = client
        .query_one(
            &binding.sql,
            vec![
                crate::terlan_native::json::Json::from_serde(serde_json::json!(
                    "typed@example.test"
                )),
                crate::terlan_native::json::Json::from_serde(serde_json::json!(1)),
            ],
        )
        .expect("run live typed SQL query")
        .expect("live typed SQL row");
    assert_eq!(
        client.decode_dynamic(row, "id").expect("decode live id"),
        VmPostgresDecodedValue::Int(1)
    );
    assert_eq!(
        client
            .decode_dynamic(row, "email")
            .expect("decode live email"),
        VmPostgresDecodedValue::String("typed@example.test".to_string())
    );
    (true, true, true)
}

fn type_check_live_sql_contract(
    source: &str,
    snapshot: &crate::database_schema::DatabaseSchemaSnapshot,
) -> Vec<crate::terlan_typeck::Diagnostic> {
    let module = crate::terlan_syntax::parse_module_as_syntax_output(source)
        .expect("parse live SQL contract");
    let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&module);
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&module, &interfaces)
            .module;
    crate::terlan_typeck::type_check_syntax_module_output_with_database_schema(
        &module,
        &resolved,
        Some(snapshot),
    )
}

fn write_live_migration_evidence(evidence: &LiveMigrationEvidence) {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(crate::validation::sql_verifier::POSTGRES_TEST_VERIFIER);
    let verifier_fingerprint = format!(
        "sha256:{}",
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("terlan crate must be nested below workspace root")
        .to_path_buf();
    let path = workspace_root.join("target/quality/vm-db-migration-live-evidence.json");
    let parent = path.parent().expect("live evidence path parent");
    fs::create_dir_all(parent).expect("create live migration evidence directory");
    let report = serde_json::json!({
        "schema": "terlan.vm-db-migration-live-evidence.v2",
        "package_command_revision": POSTGRES_COMMAND_PACKAGE_REV,
        "package_adapter_required": true,
        "package_verifier_abi": "sql_analyze",
        "package_verifier_fingerprint": verifier_fingerprint,
        "migration_snapshot_id": evidence.migration_snapshot_id,
        "schema_fingerprint": evidence.schema_fingerprint,
        "replay_migration_snapshot_id": evidence.replay_migration_snapshot_id,
        "replay_schema_fingerprint": evidence.replay_schema_fingerprint,
        "lock_conflict_observed": true,
        "failed_migration_rolled_back": true,
        "schema_drift_rejected": true,
        "live_sql_compiler_contract": evidence.live_sql_compiler_contract,
        "live_sql_parameter_order": evidence.live_sql_parameter_order,
        "live_sql_typed_row_decode": evidence.live_sql_typed_row_decode,
    });
    let text = serde_json::to_string_pretty(&report).expect("serialize live migration evidence");
    let temporary = parent.join(format!(
        ".vm-db-migration-live-evidence-{}.tmp",
        std::process::id()
    ));
    fs::write(&temporary, format!("{text}\n")).expect("write live migration evidence");
    fs::rename(temporary, path).expect("publish live migration evidence atomically");
}

fn run_db_command(
    command: &str,
    database_url: &str,
    directory: &std::path::Path,
    development: bool,
) -> ExitCode {
    let mut args = vec![command.to_string()];
    if development {
        args.push("--dev".to_string());
        args.push("--confirm".to_string());
    }
    args.extend([
        "--database-url".to_string(),
        database_url.to_string(),
        directory.display().to_string(),
    ]);
    run_cli(args)
}

fn db_cli_command(mut args: Vec<String>) -> std::process::Command {
    let mut command = std::process::Command::new(compiler_executable());
    if let Some(index) = args.iter().position(|arg| arg == "--database-url") {
        args.remove(index);
        command.env("TERLAN_DATABASE_URL", args.remove(index));
    }
    command.arg("db").args(args);
    command
}

fn run_cli(args: Vec<String>) -> ExitCode {
    let status = db_cli_command(args)
        .status()
        .expect("run package-backed database command");
    ExitCode::from(
        status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(1),
    )
}

fn acquire_test_migration_lock(
    client: &mut VmPostgresCommandClient,
    transaction: VmPostgresTransaction,
) -> VmPostgresDecodedValue {
    let row = client
        .query_one_transaction(
            transaction,
            "SELECT pg_try_advisory_xact_lock(1413829196, 1296648018) AS acquired",
            Vec::new(),
        )
        .expect("query migration lock")
        .expect("migration lock row");
    client
        .decode_dynamic(row, "acquired")
        .expect("decode migration lock")
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("compiler workspace")
        .to_path_buf()
}

fn compiler_executable() -> PathBuf {
    std::env::var_os("TERLC")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_root().join("target/debug/terlc"))
}

fn prepare_package_project(root: &Path) {
    fs::create_dir_all(root.join("src/live_probe")).expect("create non-web source directory");
    fs::write(
        root.join("src/live_probe/Probe.terl"),
        "module live_probe.Probe.\npub name(): String -> \"live database fixture\".\n",
    )
    .expect("write non-web source");
    fs::write(root.join("terlan.toml"), format!(
        "[package]\nname = \"live_probe\"\nversion = \"0.1.0\"\n[build]\nsource_roots = [\"src\"]\nartifact = \"library\"\n[dependencies]\nterlan-postgres = {{ git = \"https://github.com/terlan-lang/terlan-postgres.git\", rev = \"{POSTGRES_COMMAND_PACKAGE_REV}\" }}\n"))
        .expect("write package-selected project manifest");
    terlan_migrations::initialize_adapter(root, "postgres.Commands")
        .expect("initialize package runner");
    let local = workspace_root()
        .parent()
        .expect("workspace parent")
        .join("terlan-postgres");
    let cache = std::env::var_os("TERLAN_PACKAGE_CACHE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".terlan/packages"));
    let cached = cache.join("git").join(POSTGRES_COMMAND_PACKAGE_REV);
    if local.join(".git").exists() && !cached.exists() {
        fs::create_dir_all(cached.parent().unwrap()).expect("create package cache");
        assert!(std::process::Command::new("git")
            .args(["clone", "--quiet", "--no-checkout", "--no-local"])
            .arg(&local)
            .arg(&cached)
            .status()
            .expect("seed local package")
            .success());
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&cached)
            .args([
                "checkout",
                "--quiet",
                "--detach",
                POSTGRES_COMMAND_PACKAGE_REV
            ])
            .status()
            .expect("checkout pinned package")
            .success());
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&cached)
            .args([
                "remote",
                "set-url",
                "origin",
                "https://github.com/terlan-lang/terlan-postgres.git"
            ])
            .status()
            .expect("set package origin")
            .success());
    }
    assert!(std::process::Command::new(compiler_executable())
        .args(["package", "fetch"])
        .arg(root)
        .status()
        .expect("resolve pinned package")
        .success());
}
