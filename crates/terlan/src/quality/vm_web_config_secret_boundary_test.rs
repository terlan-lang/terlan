use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{run_vm_web_config_secret_boundary, validate_no_placeholder_report_entries};

struct TestRepo {
    root: PathBuf,
}

impl TestRepo {
    fn new(name: &str) -> io::Result<Self> {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "terlan-vm-web-config-secret-boundary-{name}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn write(&self, relative: &str, text: &str) -> io::Result<()> {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)
    }

    fn write_complete_fixture(&self) -> io::Result<()> {
        self.write(
            "crates/terlan/src/compiler/syntax/syntax_output/config.rs",
            r#"
SyntaxConfigEntryOutput SyntaxConfigValueOutput is_config_declaration_kind
parse_config_entries terlan_source_parser::parse_metadata terlan_syntax_lowering::lower_metadata
"#,
        )?;
        self.write(
            "crates/terlan/src/validation/config_contract/mod.rs",
            r#"
check_config_declarations_syntax_output config metadata entries
target-specific validators must opt in has_structured_config_entries
"#,
        )?;
        self.write(
            "std/http/Tls.terl",
            r#"
pub type Mode = Auto | Manual | Internal.
pub type Provider = LetsEncrypt | ZeroSsl.
pub type Config = passphrase_env: Option[String]
pub auto(domains: List[String], email: String): Config
pub manual(cert: String, key: String): Config
pub internal(server_name: String): Config
"#,
        )?;
        self.write(
            "std/db/Postgres.terl",
            r#"
module std.db.Postgres.
pub opaque type Pool.
pub opaque type Connection.
pub opaque type Row.
pub type Config = {url: String}.
@compiler.native
pub (config: Config) connect(): Result[Pool, Error].
@compiler.native
pub (target: Pool | Connection) query(sql: String, params: List[Json]): Result[List[Row], Error].
pub (pool: Pool) transaction[T](body: (Connection) -> Result[T, Error]): Result[T, Error] ->
    body(pool).
"#,
        )?;
        self.write(
            "std/vm/Port.terl",
            r#"
module std.vm.Port.
pub struct EnvVar {key: String, value: String}.
pub struct Command {environment: List[EnvVar]}.
pub constructor EnvVar {
    (key: String, value: String): EnvVar -> EnvVar {key: key, value: value}
}.
"#,
        )?;
        self.write(
            "std/core/Secret.terl",
            r#"
module std.core.Secret.
pub struct Secret { value: String }.
pub constructor Secret {
    (value: String): Secret -> Secret {value: value}
}.
pub redacted(): String -> "[secret]".
pub (secret: Secret) diagnostic(): String -> redacted().
pub (secret: Secret) editor_hover(): String -> redacted().
pub (secret: Secret) generated_doc(): String -> redacted().
pub (secret: Secret) panic_error(): String -> redacted().
pub (secret: Secret) support_bundle(): String -> redacted().
pub (secret: Secret) to_string(): String -> redacted().
pub (secret: Secret) trace(): String -> redacted().
"#,
        )?;
        self.write(
            "crates/terlan-project-manifest/src/config.rs",
            r#"
tls_config::Settings as ProjectServerTlsBuilder parse_server_profile
"#,
        )?;
        self.write(
            "std/http/native/src/tls_config.rs",
            r#"
pub fn validate(self)
cannot be empty domains cannot contain empty entries requires mode
mode auto requires domains mode manual requires cert and key
mode internal cannot set public or manual TLS fields
passphrase_env
"#,
        )?;
        self.write(
            "crates/terlan-project-manifest/src/parser.rs",
            r#"
unsupported [target.wasm] key unsupported section
validate_server_profile_defaults
"#,
        )?;
        self.write(
            "crates/terlan/src/commands/build/project_manifest/vm_tls.rs",
            r#"
vm_tls_plan_from_project_tls VmTlsPlan passphrase_env: tls.passphrase_env.clone()
validate_vm_tls_plan
"#,
        )?;
        self.write(
            "crates/terlan/src/commands/deploy/mod.rs",
            r#"
fn plan_server_tls passphrase_env: tls.passphrase_env.clone()
"#,
        )?;
        self.write(
            "std/http/native/src/tls_material.rs",
            r#"
pub fn manual( tls.passphrase_env.is_some()
"#,
        )?;
        self.write(
            "crates/terlan/src/runtime/vm/tls.rs",
            r#"
build_manual_server_config plan.passphrase_env.is_some()
"#,
        )?;
        self.write(
            "crates/terlan/src/commands/build/metadata.rs",
            r#"
helper_env: native.helper_env.clone()
"#,
        )?;
        self.write(
            "crates/terlan/src/commands/run/mod.rs",
            r#"
fn apply_native_helper_envs
fn discover_native_helper_envs
fn push_native_helper_env
std::env::var_os(&native.helper_env).is_some()
bindings.push((native.helper_env.clone(), helper_path))
"#,
        )?;
        self.write(
            "crates/terlan/src/commands/dev_dependencies.rs",
            r#"
validate_docker_compose_file docker-compose-types validate_postgres_environment
POSTGRES_DB POSTGRES_USER POSTGRES_PASSWORD docker compose
"#,
        )?;
        self.write(
            "crates/terlan-project-manifest/src/project_manifest_test.rs",
            r#"
project_manifest_rejects_server_tls_without_mode
project_manifest_rejects_server_tls_auto_without_domains
project_manifest_rejects_server_tls_manual_without_key
project_manifest_parses_server_production_profile
project_manifest_rejects_production_internal_server_tls
project_manifest_rejects_partial_native_rust_helper_metadata
"#,
        )?;
        self.write(
            "crates/terlan/src/commands/build/project_manifest/vm_tls_test.rs",
            "project_tls_manual_converts_to_vm_tls_plan_without_dropping_fields",
        )?;
        self.write(
            "crates/terlan/src/commands/serve/compose_test.rs",
            r#"
validate_project_compose_rejects_malformed_yaml
validate_project_compose_rejects_missing_postgres_service
validate_project_compose_rejects_empty_map_form_postgres_environment
"#,
        )?;
        self.write(
            "crates/terlan/src/commands/run/run_test.rs",
            "discover_native_helper_envs_reads_root_and_dependency_helpers",
        )?;
        self.write(
            "std/http/TlsTest.terl",
            "tls_auto_config_records_acme_defaults",
        )?;
        self.write("std/db/PostgresTest.terl", "connect_result_is_matchable")?;
        self.write(
            "std/core/SecretTest.terl",
            r#"
secret_to_string_redacts_value
secret_to_string_does_not_contain_value
secret_redaction_marker_is_stable
secret_diagnostic_redacts_value
secret_editor_hover_redacts_value
secret_generated_doc_redacts_value
secret_panic_error_redacts_value
secret_support_bundle_redacts_value
secret_trace_redacts_value
"#,
        )?;
        self.write("Makefile", COMPLETE_MAKEFILE)
    }
}

impl Drop for TestRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const COMPLETE_MAKEFILE: &str = r#"
vm-web-config-secret-boundary-check:
	vm-web-security-policy-check
	http-tls-check
	web-compose-check
	$(CARGO) run -p terlan --bin terlan-quality --quiet -- vm-web-config-secret-boundary
"#;

#[test]
fn vm_web_config_secret_boundary_writes_report_for_complete_gate() {
    let repo = TestRepo::new("complete").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");

    let summary = run_vm_web_config_secret_boundary(repo.root()).expect("quality check");

    assert_eq!(summary.config_schema_count, 7);
    assert_eq!(summary.rejected_config_count, 11);
    assert_eq!(summary.redaction_check_count, 10);
    assert_eq!(summary.secret_usage_check_count, 8);
    assert_eq!(summary.rejected_secret_path_count, 0);
    let report = fs::read_to_string(summary.report_path).expect("read report");
    assert!(report.contains("terlan-vm-web-config-secret-boundary-report-v1"));
    assert!(report.contains("std.http.Tls.Config"));
    assert!(report.contains("TLS passphrase_env is copied from manifest to VM TLS plan"));
    assert!(report.contains("native helper_env is applied to child process environments"));
    assert!(report.contains("staging.rejectedUntilProfileSpecificSecretSources"));
    assert!(report.contains("runtime-reload.rejectedUntilTypedDynamicConfigBoundary"));
    assert!(report.contains("std.core.Secret default display path redacts sensitive value"));
    assert!(report.contains("std.core.Secret diagnostic path redacts sensitive value"));
    assert!(report.contains("std.core.Secret editor-hover path redacts sensitive value"));
    assert!(report.contains("std.core.Secret generated-doc path redacts sensitive value"));
    assert!(report.contains("std.core.Secret support-bundle path redacts sensitive value"));
    assert!(report.contains("std.core.Secret trace path redacts sensitive value"));
    assert!(report.contains("std.core.Secret panic/error path redacts sensitive value"));
    assert!(report.contains("production profile with internal TLS"));
    assert!(!report.contains("std.core.Secret non-loggable value"));
    assert!(!report.contains("production dev-default rejection"));
    assert!(!report.contains("diagnostic redaction proof"));
    assert!(!report.contains("editor-hover redaction proof"));
    assert!(!report.contains("generated-doc redaction proof"));
    assert!(!report.contains("trace redaction proof"));
    assert!(!report.contains("panic/error rendering redaction proof"));
    assert!(!report.contains("support-bundle redaction proof"));
    assert!(!report.contains("stale generated config detection"));
    assert!(!report.contains("unused secret detection"));
    assert!(!report.contains("placeholder"));
    assert!(report.contains("dynamic config reload remains rejected"));
}

#[test]
fn vm_web_config_secret_boundary_rejects_placeholder_report_entries() {
    let diagnostics =
        validate_no_placeholder_report_entries("environment matrix", &["staging-placeholder"]);

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("placeholder term")),
        "expected placeholder report entry diagnostic: {diagnostics:?}"
    );
}

#[test]
fn vm_web_config_secret_boundary_accepts_repository_sources() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    run_vm_web_config_secret_boundary(&root).expect("repository config and secret policy");
}

#[test]
fn vm_web_config_secret_boundary_checks_port_declarations_instead_of_comments() {
    let repo = TestRepo::new("port-declarations").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");
    let source = fs::read_to_string(repo.root().join("std/vm/Port.terl")).expect("Port source");
    for (original, replacement, diagnostic) in [
        (
            "pub constructor EnvVar",
            "constructor EnvVar",
            "public constructor `EnvVar",
        ),
        (
            "(key: String, value: String)",
            "(value: String, key: String)",
            "public constructor `EnvVar",
        ),
        (
            "environment: List[EnvVar]",
            "environment: List[String]",
            "public `Command` struct",
        ),
        (
            "pub struct EnvVar",
            "struct EnvVar",
            "public `EnvVar` struct",
        ),
    ] {
        let changed = format!("// {original}\n{}", source.replace(original, replacement));
        repo.write("std/vm/Port.terl", &changed)
            .expect("rewrite Port source");
        let error =
            run_vm_web_config_secret_boundary(repo.root()).expect_err("invalid Port contract");
        assert!(error.contains(diagnostic), "{error}");
    }
}

#[test]
fn vm_web_config_secret_boundary_requires_secret_constructor() {
    let repo = TestRepo::new("secret-constructor").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");
    let path = repo.root().join("std/core/Secret.terl");
    let source = fs::read_to_string(&path).expect("Secret source");
    repo.write(
        "std/core/Secret.terl",
        &source.replace(
            "pub constructor Secret {\n    (value: String): Secret -> Secret {value: value}\n}.\n",
            "pub new(value: String): Secret -> Secret {value: value}.\n",
        ),
    )
    .expect("rewrite Secret source");

    let error = run_vm_web_config_secret_boundary(repo.root())
        .expect_err("free-function construction should fail");
    assert!(error.contains("public constructor `Secret(value: String): Secret`"));
}

#[test]
fn vm_web_config_secret_boundary_rejects_receiver_signature_drift() {
    let repo = TestRepo::new("receiver-signature-drift").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");
    let path = repo.root().join("std/db/Postgres.terl");
    let source = fs::read_to_string(&path).expect("Postgres source");
    repo.write(
        "std/db/Postgres.terl",
        &source.replace(
            "pub (config: Config) connect(): Result[Pool, Error].",
            "pub connect(config: Config): Result[Pool, Error].",
        ),
    )
    .expect("rewrite Postgres source");

    let error = run_vm_web_config_secret_boundary(repo.root())
        .expect_err("free-function drift should fail");

    assert!(error.contains("pub (config: Config) connect()"), "{error}");
}

#[test]
fn vm_web_config_secret_boundary_requires_package_tls_policy() {
    for (owner, legacy, anchor) in [
        (
            "std/http/native/src/tls_config.rs",
            "crates/terlan-project-manifest/src/config.rs",
            "mode manual requires cert and key",
        ),
        (
            "std/http/native/src/tls_material.rs",
            "crates/terlan/src/commands/serve/tls/acme_runtime.rs",
            "tls.passphrase_env.is_some()",
        ),
    ] {
        let repo = TestRepo::new("package-tls-policy").unwrap();
        repo.write_complete_fixture().unwrap();
        let source = fs::read_to_string(repo.root().join(owner)).unwrap();
        repo.write(owner, &source.replace(anchor, "")).unwrap();
        repo.write(legacy, anchor).unwrap();
        let error = run_vm_web_config_secret_boundary(repo.root()).unwrap_err();
        assert!(error.contains(owner) && error.contains(anchor), "{error}");
    }
}

#[test]
fn vm_web_config_secret_boundary_rejects_missing_tls_std_anchor() {
    let repo = TestRepo::new("missing-tls-anchor").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");
    let path = repo.root().join("std/http/Tls.terl");
    let source = fs::read_to_string(&path).expect("tls source");
    repo.write(
        "std/http/Tls.terl",
        &source.replace("passphrase_env: Option[String]", ""),
    )
    .expect("rewrite TLS source");

    let error = run_vm_web_config_secret_boundary(repo.root()).expect_err("anchor should fail");

    assert!(error.contains("passphrase_env: Option[String]"));
}

#[test]
fn vm_web_config_secret_boundary_rejects_unconsumed_native_helper_env() {
    let repo = TestRepo::new("unconsumed-native-helper-env").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");
    let path = repo.root().join("crates/terlan/src/commands/run/mod.rs");
    let source = fs::read_to_string(&path).expect("run source");
    repo.write(
        "crates/terlan/src/commands/run/mod.rs",
        &source.replace(
            "bindings.push((native.helper_env.clone(), helper_path))",
            "",
        ),
    )
    .expect("rewrite run source");

    let error = run_vm_web_config_secret_boundary(repo.root()).expect_err("anchor should fail");

    assert!(error.contains("native helper runtime secret usage"));
    assert!(error.contains("bindings.push((native.helper_env.clone(), helper_path))"));
}

#[test]
fn vm_web_config_secret_boundary_rejects_unconsumed_tls_passphrase_env() {
    let repo = TestRepo::new("unconsumed-tls-passphrase-env").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");
    let path = repo.root().join("crates/terlan/src/runtime/vm/tls.rs");
    let source = fs::read_to_string(&path).expect("VM TLS source");
    repo.write(
        "crates/terlan/src/runtime/vm/tls.rs",
        &source.replace("plan.passphrase_env.is_some()", ""),
    )
    .expect("rewrite VM TLS source");

    let error = run_vm_web_config_secret_boundary(repo.root()).expect_err("anchor should fail");

    assert!(error.contains("VM runtime TLS secret usage"));
    assert!(error.contains("plan.passphrase_env.is_some()"));
}

#[test]
fn vm_web_config_secret_boundary_rejects_missing_compose_anchor() {
    let repo = TestRepo::new("missing-compose-anchor").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");
    let path = repo
        .root()
        .join("crates/terlan/src/commands/dev_dependencies.rs");
    let source = fs::read_to_string(&path).expect("compose source");
    repo.write(
        "crates/terlan/src/commands/dev_dependencies.rs",
        &source.replace("POSTGRES_PASSWORD", ""),
    )
    .expect("rewrite compose source");

    let error = run_vm_web_config_secret_boundary(repo.root()).expect_err("anchor should fail");

    assert!(error.contains("POSTGRES_PASSWORD"));
}

#[test]
fn vm_web_config_secret_boundary_rejects_missing_make_gate_term() {
    let repo = TestRepo::new("missing-gate-term").expect("fixture");
    repo.write_complete_fixture().expect("write fixture");
    repo.write(
        "Makefile",
        &COMPLETE_MAKEFILE.replace("web-compose-check", ""),
    )
    .expect("rewrite makefile");

    let error = run_vm_web_config_secret_boundary(repo.root()).expect_err("gate should fail");

    assert!(error.contains("web-compose-check"));
}
