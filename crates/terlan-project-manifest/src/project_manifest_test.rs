use super::*;
use std::path::PathBuf;

pub(super) fn parse_project_manifest(
    source: &str,
    path: &Path,
) -> Result<ProjectManifest<()>, String> {
    super::parse_project_manifest(source, path).map_err(|error| error.to_string())
}

/// Returns a stable synthetic manifest path for parser tests.
///
/// Inputs:
/// - No inputs.
///
/// Output:
/// - Path used in parser diagnostics.
///
/// Transformation:
/// - Builds a path without touching the filesystem.
pub(super) fn manifest_path() -> PathBuf {
    PathBuf::from("terlan.toml")
}

#[test]
fn project_manifest_parses_package_name_with_default_source_root() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse");

    assert_eq!(parsed.package.name, "demo");
    assert_eq!(parsed.package.version, "0.0.1");
    assert_eq!(parsed.package.namespace, None);
    assert_eq!(parsed.source_roots, vec!["src"]);
    assert_eq!(parsed.artifact, ProjectArtifactKind::TerlanVm);
}

#[test]
fn project_manifest_parses_package_namespace() {
    let parsed = parse_project_manifest(
            "[package]\nname = \"std-native-polars\"\nversion = \"0.0.4\"\nnamespace = \"std.native.polars\"\n",
            &manifest_path(),
        )
        .expect("manifest should parse package namespace");

    assert_eq!(parsed.package.name, "std-native-polars");
    assert_eq!(
        parsed.package.namespace.as_deref(),
        Some("std.native.polars")
    );
}

#[test]
fn project_manifest_parses_backend_neutral_accelerator_descriptor() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.9\"\n\n[accelerator]\nschema = 1\ndescriptor = \"accelerator.toml\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse generic accelerator metadata");

    assert_eq!(
        parsed.accelerator,
        Some(model::ProjectAccelerator {
            schema: 1,
            descriptor: "accelerator.toml".to_string(),
            contract: None,
        })
    );
}

#[test]
fn project_manifest_rejects_unknown_or_unsafe_accelerator_descriptors() {
    let unknown = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.9\"\n\n[accelerator]\nschema = 2\ndescriptor = \"accelerator.toml\"\n",
        &manifest_path(),
    )
    .expect_err("unknown schema must fail");
    assert!(unknown.contains("unsupported [accelerator] schema `2`"));

    let traversal = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.9\"\n\n[accelerator]\nschema = 1\ndescriptor = \"../accelerator.toml\"\n",
        &manifest_path(),
    )
    .expect_err("descriptor traversal must fail");
    assert!(traversal.contains("package-relative .toml path without traversal"));
}

#[test]
fn project_manifest_rejects_invalid_package_namespace() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\nnamespace = \"std.Native\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject invalid package namespace");

    assert!(err.contains("namespace `std.Native` segments must start"));
}

#[test]
fn project_manifest_parses_explicit_source_roots() {
    let parsed = parse_project_manifest(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = [\"src\", \"lib\"]\nartifact = \"terlan-vm\"\n",
            &manifest_path(),
        )
        .expect("manifest should parse");

    assert_eq!(parsed.package.name, "demo");
    assert_eq!(parsed.package.version, "0.0.1");
    assert_eq!(parsed.source_roots, vec!["src", "lib"]);
    assert_eq!(parsed.artifact, ProjectArtifactKind::TerlanVm);
}

#[test]
fn project_manifest_parses_script_aliases() {
    let parsed = parse_project_manifest(
        "\
[package]
name = \"demo\"
version = \"0.0.1\"

[scripts]
seed = \"scripts/SeedDatabase.terls\"
db.reset = \"scripts/db/Reset.terls\"
",
        &manifest_path(),
    )
    .expect("manifest should parse script aliases");

    assert_eq!(
        parsed.scripts,
        vec![
            ProjectScript {
                name: "seed".to_string(),
                path: "scripts/SeedDatabase.terls".to_string(),
            },
            ProjectScript {
                name: "db.reset".to_string(),
                path: "scripts/db/Reset.terls".to_string(),
            },
        ]
    );
}

#[test]
fn project_manifest_rejects_unsafe_script_path() {
    let err = parse_project_manifest(
        "\
[package]
name = \"demo\"
version = \"0.0.1\"

[scripts]
seed = \"../SeedDatabase.terl\"
",
        &manifest_path(),
    )
    .expect_err("manifest should reject unsafe script path");

    assert!(err.contains("cannot use current-directory or parent traversal"));
}

#[test]
fn project_manifest_parses_library_artifact_kind() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nartifact = \"library\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse library artifact kind");

    assert_eq!(parsed.artifact, ProjectArtifactKind::Library);
}

#[test]
fn project_manifest_wasm_parses_core_target_metadata() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nartifact = \"wasm-core\"\n\n[target.wasm]\nprofile = \"core\"\nexports = [\"main.Math.add\"]\nvalidation_engine = \"wasmtime\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse wasm core target metadata");

    assert_eq!(parsed.artifact, ProjectArtifactKind::WasmCore);
    assert_eq!(
        parsed.wasm_target,
        Some(ProjectWasmTarget {
            profile: ProjectWasmProfile::Core,
            exports: vec!["main.Math.add".to_string()],
            bridge: None,
            capabilities: Vec::new(),
            world: None,
            validation_engine: Some("wasmtime".to_string()),
        })
    );
    assert_eq!(parsed.wasi_target, None);
}

#[test]
fn project_manifest_wasm_parses_browser_target_metadata() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nartifact = \"wasm-browser\"\n\n[target.wasm]\nprofile = \"browser\"\nexports = [\"app.TodoList\", \"app.TodoStore\"]\nbridge = \"generated-js\"\ncapabilities = [\"browser.console\", \"browser.scope\", \"browser.fetch\"]\nvalidation_engine = \"browser-playwright\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse wasm browser target metadata");

    assert_eq!(parsed.artifact, ProjectArtifactKind::WasmBrowser);
    assert_eq!(
        parsed.wasm_target,
        Some(ProjectWasmTarget {
            profile: ProjectWasmProfile::Browser,
            exports: vec!["app.TodoList".to_string(), "app.TodoStore".to_string()],
            bridge: Some("generated-js".to_string()),
            capabilities: vec![
                "browser.console".to_string(),
                "browser.scope".to_string(),
                "browser.fetch".to_string(),
            ],
            world: None,
            validation_engine: Some("browser-playwright".to_string()),
        })
    );
}

#[test]
fn project_manifest_wasm_parses_wasi_cli_target_metadata() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nartifact = \"wasi-cli\"\n\n[target.wasi]\nprofile = \"cli\"\nworld = \"wasi:cli/command\"\ncapabilities = [\"stdio\", \"args\", \"env\", \"filesystem.read\"]\nvalidation_engine = \"wasmtime\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse wasi cli target metadata");

    assert_eq!(parsed.artifact, ProjectArtifactKind::WasiCli);
    assert_eq!(
        parsed.wasi_target,
        Some(ProjectWasiTarget {
            profile: ProjectWasiProfile::Cli,
            world: Some("wasi:cli/command".to_string()),
            capabilities: vec![
                "stdio".to_string(),
                "args".to_string(),
                "env".to_string(),
                "filesystem.read".to_string(),
            ],
            validation_engine: Some("wasmtime".to_string()),
        })
    );
    assert_eq!(parsed.wasm_target, None);
}

#[test]
fn project_manifest_wasm_rejects_artifact_without_target_section() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nartifact = \"wasm-core\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject wasm artifact without target section");

    assert!(err.contains("[build] artifact `wasm-core` requires [target.wasm]"));
}

#[test]
fn project_manifest_wasm_rejects_mismatched_wasi_profile() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nartifact = \"wasi-http\"\n\n[target.wasi]\nprofile = \"cli\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject mismatched wasi target profile");

    assert!(err.contains("[build] artifact `wasi-http` does not match [target.wasi] profile `cli`"));
}

#[test]
fn project_manifest_parses_web_assets_config() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[web.assets]\ndirectory = \"assets\"\npublic_path = \"/assets\"\ninline_limit = 8192\nrsbuild_config = \"rsbuild.config.mjs\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse web asset config");

    assert_eq!(
        parsed.web_assets,
        Some(ProjectWebAssets {
            directory: "assets".to_string(),
            public_path: Some("/assets".to_string()),
            inline_limit: Some(8192),
            rsbuild_config: Some("rsbuild.config.mjs".to_string()),
            html_template: None,
            styles: Vec::new(),
        })
    );
}

#[test]
fn project_manifest_styles_preserve_mixed_input_order_and_require_assets() {
    let header = "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[web.assets]\n";
    let parsed = parse_project_manifest(
        &format!("{header}directory = \"assets\"\nstyles = [\"assets/base.css\", \"src/demo/Styles.terl\"]\n"),
        &manifest_path(),
    ).unwrap();
    assert_eq!(
        parsed.web_assets.unwrap().styles,
        ["assets/base.css", "src/demo/Styles.terl"]
    );
    let error = parse_project_manifest(
        &format!("{header}styles = [\"src/demo/Styles.terl\"]\n"),
        &manifest_path(),
    )
    .unwrap_err();
    assert!(error.contains("requires directory"));
}

#[test]
fn project_manifest_accepts_integration_flow_config() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[integration.default]\ntraits = [\"compose-db\", \"web-build\", \"web-server\", \"http-checks\", \"websocket-checks\"]\nhttp_checks = [\"GET:/health:200:ok\"]\nwebsocket_checks = [\"PAIR:/ws?player=Ada:lobby_waiting:/ws?player=Grace:match_found:match_found\"]\n",
        &manifest_path(),
    )
    .expect("manifest should accept integration flow config");

    assert_eq!(parsed.package.name, "demo");
}

#[test]
fn project_manifest_parses_server_tls_manual_config() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server.tls]\nmode = \"manual\"\ncert = \"cert.pem\"\nkey = \"key.pem\"\npassphrase_env = \"TERLAN_TLS_PASSPHRASE\"\nca = \"ca.pem\"\nserver_name = \"localhost\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse server tls manual config");

    assert_eq!(
        parsed.server_tls,
        Some(ProjectServerTls {
            mode: ProjectServerTlsMode::Manual,
            domains: Vec::new(),
            email: None,
            primary_provider: None,
            fallback_provider: None,
            cert: Some("cert.pem".to_string()),
            key: Some("key.pem".to_string()),
            passphrase_env: Some("TERLAN_TLS_PASSPHRASE".to_string()),
            ca: Some("ca.pem".to_string()),
            server_name: Some("localhost".to_string()),
            trust_local: None,
        })
    );
}

#[test]
fn project_manifest_parses_server_production_profile() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server]\nprofile = \"production\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse production server profile");

    assert_eq!(
        parsed.server_profile,
        Some(ProjectServerProfile::Production)
    );
}

#[test]
fn project_manifest_accepts_absent_server_tls_config() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse without server tls config");

    assert_eq!(parsed.server_tls, None);
}

#[test]
fn project_manifest_rejects_production_internal_server_tls() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server]\nprofile = \"production\"\n\n[server.tls]\nmode = \"internal\"\nserver_name = \"localhost\"\ntrust_local = true\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject production internal server tls config");

    assert!(err.contains("[server] profile production cannot use [server.tls] mode internal"));
}

#[test]
fn project_manifest_rejects_server_tls_without_mode() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server.tls]\ncert = \"cert.pem\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject server tls without mode");

    assert!(err.contains("[server.tls] requires mode"));
}

#[test]
fn project_manifest_parses_server_tls_auto_config() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server.tls]\nmode = \"auto\"\ndomains = [\"example.com\"]\nemail = \"admin@example.com\"\nprimary_provider = \"letsencrypt\"\nfallback_provider = \"zerossl\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse server tls auto config");

    assert_eq!(
        parsed.server_tls,
        Some(ProjectServerTls {
            mode: ProjectServerTlsMode::Auto,
            domains: vec!["example.com".to_string()],
            email: Some("admin@example.com".to_string()),
            primary_provider: Some(ProjectServerTlsProvider::LetsEncrypt),
            fallback_provider: Some(ProjectServerTlsProvider::ZeroSsl),
            cert: None,
            key: None,
            passphrase_env: None,
            ca: None,
            server_name: None,
            trust_local: None,
        })
    );
}

#[test]
fn project_manifest_rejects_server_tls_auto_without_domains() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server.tls]\nmode = \"auto\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject automatic TLS without domains");

    assert!(err.contains("mode auto requires domains"));
}

/// Verifies automatic TLS rejects fields owned by manual/internal modes.
///
/// Inputs:
/// - Project manifest with `mode = "auto"` plus a local CA field.
///
/// Output:
/// - Test passes when parser rejects the mixed-mode TLS configuration.
///
/// Transformation:
/// - Locks ACME mode as provider/domain metadata only, so future rustls/ACME
///   serving does not inherit contradictory certificate-source config.
#[test]
fn project_manifest_rejects_server_tls_auto_manual_or_internal_fields() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server.tls]\nmode = \"auto\"\ndomains = [\"example.com\"]\nca = \"ca.pem\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject automatic TLS with manual/internal fields");

    assert!(err.contains("mode auto cannot set manual or internal TLS fields"));
}

#[test]
fn project_manifest_rejects_server_tls_manual_without_key() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server.tls]\nmode = \"manual\"\ncert = \"cert.pem\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject incomplete manual server tls config");

    assert!(err.contains("mode manual requires cert and key"));
}

#[test]
fn project_manifest_parses_server_tls_internal_config() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server.tls]\nmode = \"internal\"\nserver_name = \"localhost\"\ntrust_local = true\n",
        &manifest_path(),
    )
    .expect("manifest should parse server tls internal config");

    assert_eq!(
        parsed.server_tls,
        Some(ProjectServerTls {
            mode: ProjectServerTlsMode::Internal,
            domains: Vec::new(),
            email: None,
            primary_provider: None,
            fallback_provider: None,
            cert: None,
            key: None,
            passphrase_env: None,
            ca: None,
            server_name: Some("localhost".to_string()),
            trust_local: Some(true),
        })
    );
}

#[test]
fn project_manifest_rejects_server_tls_internal_with_public_fields() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server.tls]\nmode = \"internal\"\ndomains = [\"example.com\"]\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject internal TLS with public fields");

    assert!(err.contains("mode internal cannot set public or manual TLS fields"));
}

#[test]
fn project_manifest_rejects_server_tls_manual_acme_provider() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[server.tls]\nmode = \"manual\"\ncert = \"cert.pem\"\nkey = \"key.pem\"\nprimary_provider = \"letsencrypt\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject manual tls ACME provider");

    assert!(err.contains("mode manual cannot set ACME providers"));
}

#[test]
fn project_manifest_accepts_absent_web_assets_config() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse without web asset config");

    assert_eq!(parsed.web_assets, None);
}

#[test]
fn project_manifest_rejects_incomplete_web_assets_config() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[web.assets]\ninline_limit = 8192\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject incomplete web asset config");

    assert!(err.contains("[web.assets] requires directory"));
}

#[test]
fn project_manifest_rejects_invalid_web_assets_inline_limit() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[web.assets]\ndirectory = \"assets\"\ninline_limit = \"8192\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject string inline limit");

    assert!(err.contains("non-negative integer"));
}

#[test]
fn project_manifest_rejects_missing_package_name() {
    let err = parse_project_manifest("[package]\nversion = \"0.0.1\"\n", &manifest_path())
        .expect_err("manifest should reject missing package name");

    assert!(err.contains("requires [package] name"));
}

#[test]
fn project_manifest_rejects_missing_package_version() {
    let err = parse_project_manifest("[package]\nname = \"demo\"\n", &manifest_path())
        .expect_err("manifest should reject missing package version");

    assert!(err.contains("requires [package] version"));
}

#[test]
fn project_manifest_rejects_invalid_package_name() {
    let err = parse_project_manifest(
        "[package]\nname = \"Demo\"\nversion = \"0.0.1\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject invalid package name");

    assert!(err.contains("must start with a lowercase ASCII letter"));
}

#[test]
fn project_manifest_rejects_invalid_package_version() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.1\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject invalid package version");

    assert!(err.contains("major.minor.patch"));
}

#[test]
fn project_manifest_rejects_unsupported_artifact_kind() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nartifact = \"unknown\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject unsupported artifact kind");

    assert!(err.contains("unsupported [build] artifact `unknown`"));
    assert!(err.contains("supported artifacts: terlan-vm, library"));
}

/// Verifies manifest parsing rejects empty source-root entries.
///
/// Inputs:
/// - A manifest with `source_roots = ["src", ""]`.
///
/// Output:
/// - Test passes when parsing returns a source-root diagnostic.
///
/// Transformation:
/// - Exercises an adversarial project layout shape that could otherwise create
///   accidental repository-root traversal during build discovery.
#[test]
fn adversarial_project_manifest_rejects_empty_source_root_entries() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = [\"src\", \"\"]\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject empty source root entries");

    assert!(err.contains("source_roots cannot contain empty entries"));
}

#[test]
fn adversarial_project_manifest_rejects_empty_source_root_list() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = []\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject empty source root lists");

    assert!(err.contains("project manifest string array cannot be empty"));
}

#[test]
fn adversarial_project_manifest_rejects_absolute_source_root() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = [\"/tmp/generated\"]\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject absolute source roots");

    assert!(err.contains("source_root `/tmp/generated` must be package-relative"));
}

#[test]
fn adversarial_project_manifest_rejects_parent_traversal_source_root() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = [\"../sibling\"]\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject source roots that escape the package");

    assert!(
        err.contains("source_root `../sibling` cannot use current-directory or parent traversal")
    );
}

#[test]
fn adversarial_project_manifest_rejects_current_directory_source_root() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = [\".\"]\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject ambiguous current-directory source root");

    assert!(err.contains("source_root `.` cannot use current-directory or parent traversal"));
}

#[test]
fn adversarial_project_manifest_rejects_duplicate_source_roots() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = [\"src\", \"src\"]\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject duplicate source roots");

    assert!(err.contains("source_root `src` is declared more than once"));
}

#[test]
fn adversarial_project_manifest_rejects_whitespace_padded_source_root() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = [\" src\"]\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject whitespace-padded source roots");

    assert!(err.contains("source_root ` src` cannot contain leading or trailing whitespace"));
}

#[test]
fn project_manifest_parses_script_entrypoints() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[scripts]\nseed-db = \"scripts/SeedDatabase.terls\"\nreports.daily = \"scripts/reports/Daily.terls\"\n",
        &manifest_path(),
    )
    .expect("manifest should parse script entrypoints");

    assert_eq!(
        parsed.scripts,
        vec![
            ProjectScript {
                name: "seed-db".to_string(),
                path: "scripts/SeedDatabase.terls".to_string(),
            },
            ProjectScript {
                name: "reports.daily".to_string(),
                path: "scripts/reports/Daily.terls".to_string(),
            },
        ]
    );
}

#[test]
fn adversarial_project_manifest_rejects_duplicate_script_aliases() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[scripts]\nseed = \"scripts/Seed.terls\"\nseed = \"scripts/Other.terls\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject duplicate script aliases");

    assert!(err.contains("[scripts] alias `seed` is declared more than once"));
}

#[test]
fn adversarial_project_manifest_rejects_invalid_script_alias() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[scripts]\nSeed = \"scripts/Seed.terls\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject invalid script aliases");

    assert!(err.contains("[scripts] alias `Seed` may contain only lowercase ASCII"));
}

#[test]
fn adversarial_project_manifest_rejects_absolute_script_path() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[scripts]\nseed = \"/tmp/Seed.terls\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject absolute script paths");

    assert!(err.contains("[scripts] path `/tmp/Seed.terls` must be package-relative"));
}

#[test]
fn adversarial_project_manifest_rejects_parent_traversal_script_path() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[scripts]\nseed = \"../Seed.terls\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject script paths that escape the package");

    assert!(err.contains(
        "[scripts] path `../Seed.terls` cannot use current-directory or parent traversal"
    ));
}

#[test]
fn adversarial_project_manifest_rejects_non_terlan_script_path() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[scripts]\nseed = \"scripts/Seed.txt\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject non-Terlan script paths");

    assert!(err.contains("[scripts] path `scripts/Seed.txt` must point to a .terls file"));
}

#[test]
fn project_manifest_rejects_unsupported_section() {
    let err = parse_project_manifest("[workspace]\nfoo = \"bar\"\n", &manifest_path())
        .expect_err("manifest should reject unsupported section");

    assert!(err.contains("unsupported project manifest section `workspace`"));
}

#[test]
fn project_manifest_admits_validated_serve_limits_without_owning_runtime_config() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"registry\"\nversion = \"0.0.1\"\n\n[serve]\nmax_request_bytes = 67174400\nmax_body_bytes = 67108864\n",
        &manifest_path(),
    )
    .expect("validated serve section");
    assert_eq!(parsed.package.name, "registry");

    let error = parse_project_manifest(
        "[package]\nname = \"registry\"\nversion = \"0.0.1\"\n\n[serve]\nunbounded_uploads = true\n",
        &manifest_path(),
    )
    .expect_err("unknown serve key");
    assert!(error.contains("unsupported [serve] key `unbounded_uploads`"));
}

#[test]
fn project_manifest_parses_semantic_deployment_intent_without_values() {
    let parsed = parse_project_manifest(
        r#"[package]
name = "registry"
version = "0.1.0"

[deploy]
environment = ["PORT", "DATABASE_URL"]
secrets = ["DATABASE_URL"]
migrations = ["priv/migrations/001_initial.sql"]
outbound_network = ["objects.example.test:443"]
rollback = "migration-compatible"

[deploy.health]
path = "/health"
interval_secs = 15
timeout_secs = 3

[deploy.resources]
cpu_millis = 500
memory_mb = 384
processes = 2
"#,
        &manifest_path(),
    )
    .expect("manifest should parse semantic deployment intent");

    assert_eq!(
        parsed.deployment,
        Some(ProjectDeployment {
            environment: vec!["PORT".to_string(), "DATABASE_URL".to_string()],
            secrets: vec!["DATABASE_URL".to_string()],
            migrations: vec!["priv/migrations/001_initial.sql".to_string()],
            outbound_network: vec!["objects.example.test:443".to_string()],
            rollback: ProjectRollbackCompatibility::MigrationCompatible,
            health: Some(ProjectDeployHealth {
                path: "/health".to_string(),
                interval_secs: 15,
                timeout_secs: 3,
            }),
            resources: Some(ProjectDeployResources {
                cpu_millis: 500,
                memory_mb: 384,
                processes: 2,
            }),
        })
    );
}

#[test]
fn project_manifest_rejects_secret_values_and_undeclared_secret_names() {
    for (source, sensitive) in [
        (
            r#"[package]
name = "demo"
version = "0.0.1"

[deploy]
environment = ["DATABASE_URL"]
secrets = ["postgres://secret@localhost/db"]
"#,
            "postgres://secret@localhost/db",
        ),
        (
            r#"[package]
name = "demo"
version = "0.0.1"

[deploy]
environment = ["PORT"]
secrets = ["DATABASE_URL"]
"#,
            "DATABASE_URL",
        ),
    ] {
        let error = parse_project_manifest(source, &manifest_path())
            .expect_err("manifest should reject secret values or undeclared references");
        assert!(
            error.contains("POSIX environment-name syntax")
                || error.contains("must also appear in environment"),
            "{error}"
        );
        assert!(
            !error.contains(sensitive),
            "diagnostic reflected secret text: {error}"
        );
    }
}

#[test]
fn project_manifest_rejects_duplicate_secret_names_without_echoing_them() {
    let error = parse_project_manifest(
        r#"[package]
name = "demo"
version = "0.0.1"

[deploy]
environment = ["PRIVATE_TOKEN"]
secrets = ["PRIVATE_TOKEN", "PRIVATE_TOKEN"]
"#,
        &manifest_path(),
    )
    .expect_err("manifest should reject duplicate secret names");
    assert!(error.contains("duplicate secret name"), "{error}");
    assert!(
        !error.contains("PRIVATE_TOKEN"),
        "diagnostic reflected secret text: {error}"
    );
}

#[test]
fn project_manifest_rejects_machine_local_deployment_paths_and_urls() {
    for (source, expected) in [
        (
            r#"[package]
name = "demo"
version = "0.0.1"

[deploy]
migrations = ["/home/operator/migration.sql"]
"#,
            "package-relative path",
        ),
        (
            r#"[package]
name = "demo"
version = "0.0.1"

[deploy]
outbound_network = ["https://api.example.test/v1"]
"#,
            "host:port",
        ),
    ] {
        let error = parse_project_manifest(source, &manifest_path())
            .expect_err("manifest should reject machine-local deployment metadata");
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn project_manifest_accepts_generated_html_template_and_rejects_empty_path() {
    let manifest = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n[web.assets]\ndirectory = \"assets\"\nhtml_template = \"_build/templates/index.html\"\n",
        &manifest_path(),
    ).unwrap();
    assert_eq!(
        manifest.web_assets.unwrap().html_template.as_deref(),
        Some("_build/templates/index.html")
    );
    let error = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n[web.assets]\ndirectory = \"assets\"\nhtml_template = \" \"\n",
        &manifest_path(),
    ).unwrap_err();
    assert!(error.contains("html_template cannot be empty"));
}

#[test]
fn project_manifest_parses_native_rust_helper_metadata() {
    let parsed = parse_project_manifest(
            "[package]\nname = \"terlan-polars\"\nversion = \"0.1.0\"\n\n[native.rust]\ncrate = \"terlan_polars_native\"\npath = \"native\"\nhelper = \"terlan-polars-native-boundary\"\nhelper_env = \"TERLAN_NATIVE_BOUNDARY_HELPER_PATH\"\nfeatures = [\"real-polars\"]\n",
            &manifest_path(),
        )
        .expect("manifest should parse native Rust helper metadata");

    assert_eq!(
        parsed.native_rust,
        Some(ProjectNativeRust {
            crate_name: "terlan_polars_native".to_string(),
            path: "native".to_string(),
            helper: "terlan-polars-native-boundary".to_string(),
            helper_env: "TERLAN_NATIVE_BOUNDARY_HELPER_PATH".to_string(),
            features: vec!["real-polars".to_string()],
        })
    );
}

#[test]
fn project_manifest_rejects_partial_native_rust_helper_metadata() {
    let err = parse_project_manifest(
        "[package]\nname = \"terlan-polars\"\nversion = \"0.1.0\"\n\n[native.rust]\ncrate = \"terlan_polars_native\"\npath = \"native\"\nhelper = \"terlan-polars-native-boundary\"\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject partial native Rust helper metadata");

    assert!(err.contains("[native.rust] requires `helper_env`"));
}
