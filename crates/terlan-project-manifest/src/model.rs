pub use terlan_http_native::tls_config::{
    Config as ProjectServerTls, Mode as ProjectServerTlsMode, Provider as ProjectServerTlsProvider,
};

/// Parsed Terlan project manifest.
///
/// Inputs:
/// - Produced from `terlan.toml`.
///
/// Output:
/// - Build-owned project metadata used by future project-directory builds.
///
/// Transformation:
/// - Stores the package identity, declared source roots, and requested artifact
///   kind after project package validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectManifest<Contract> {
    pub package: ProjectPackage,
    pub sql_verifier: Option<String>,
    pub source_roots: Vec<String>,
    pub artifact: ProjectArtifactKind,
    pub scripts: Vec<ProjectScript>,
    pub wasm_target: Option<ProjectWasmTarget>,
    pub wasi_target: Option<ProjectWasiTarget>,
    pub web_assets: Option<ProjectWebAssets>,
    pub server_profile: Option<ProjectServerProfile>,
    pub server_tls: Option<ProjectServerTls>,
    pub native_rust: Option<ProjectNativeRust>,
    pub accelerator: Option<ProjectAccelerator<Contract>>,
    pub deployment: Option<ProjectDeployment>,
    pub dependencies: Vec<ProjectDependency>,
}

/// Cloud-portable deployment intent from `[deploy]` and its child sections.
///
/// This metadata names runtime inputs and limits but never contains environment
/// or secret values. Compiler-derived release, route, handler, and source
/// identities remain outside this user-authored structure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDeployment {
    pub environment: Vec<String>,
    pub secrets: Vec<String>,
    pub migrations: Vec<String>,
    pub outbound_network: Vec<String>,
    pub rollback: ProjectRollbackCompatibility,
    pub health: Option<ProjectDeployHealth>,
    pub resources: Option<ProjectDeployResources>,
}

/// HTTP health-check intent for the single native service profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDeployHealth {
    pub path: String,
    pub interval_secs: u64,
    pub timeout_secs: u64,
}

/// Portable runtime resource hints, not provider instance selections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDeployResources {
    pub cpu_millis: u64,
    pub memory_mb: u64,
    pub processes: u64,
}

/// Rollback admission policy carried into the Cloud release contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectRollbackCompatibility {
    Stateless,
    MigrationCompatible,
    Manual,
}

/// Versioned package-relative accelerator descriptor reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectAccelerator<Contract> {
    pub schema: u64,
    pub descriptor: String,
    pub contract: Option<Contract>,
}

/// Parsed package metadata from `[package]`.
///
/// Inputs:
/// - Produced from the manifest `[package]` table.
///
/// Output:
/// - Stable package identity for project build diagnostics and future artifact
///   metadata.
///
/// Transformation:
/// - Keeps only fields admitted into the A0.42.1 project package boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPackage {
    pub name: String,
    pub version: String,
    pub namespace: Option<String>,
    pub description: Option<String>,
    pub license: Option<String>,
    pub repository: Option<String>,
    pub compiler: Option<String>,
    pub links: Vec<String>,
}

/// Parsed project-local runnable script alias.
///
/// Inputs:
/// - Produced from `[scripts] alias = "scripts/Name.terls"` entries.
///
/// Output:
/// - Stable alias and package-relative source path used by script discovery
///   and `terlc run script <alias>`.
///
/// Transformation:
/// - Keeps script naming metadata separate from build source roots so small
///   runnable files can be discovered without becoming production startup
///   entrypoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectScript {
    pub name: String,
    pub path: String,
}

/// Parsed executable artifact kind from `[build]`.
///
/// Inputs:
/// - Produced from the manifest `[build] artifact` value or its default.
///
/// Output:
/// - Stable artifact kind for target packaging decisions.
///
/// Transformation:
/// - Narrows manifest text to the package artifact modes admitted by the
///   current 0.0.1 package contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectArtifactKind {
    TerlanVm,
    Library,
    WasmCore,
    WasmBrowser,
    WasmComponent,
    WasiCli,
    WasiHttp,
    WasiWorker,
}

impl ProjectArtifactKind {
    /// Returns the manifest spelling for the artifact kind.
    ///
    /// Inputs:
    /// - `self`: parsed artifact kind.
    ///
    /// Output:
    /// - Static manifest spelling.
    ///
    /// Transformation:
    /// - Converts the enum to the package-contract string used in diagnostics
    ///   and build metadata.
    pub fn as_str(self) -> &'static str {
        match self {
            ProjectArtifactKind::TerlanVm => "terlan-vm",
            ProjectArtifactKind::Library => "library",
            ProjectArtifactKind::WasmCore => "wasm-core",
            ProjectArtifactKind::WasmBrowser => "wasm-browser",
            ProjectArtifactKind::WasmComponent => "wasm-component",
            ProjectArtifactKind::WasiCli => "wasi-cli",
            ProjectArtifactKind::WasiHttp => "wasi-http",
            ProjectArtifactKind::WasiWorker => "wasi-worker",
        }
    }
}

/// Parsed WebAssembly target reservation from `[target.wasm]`.
///
/// Inputs:
/// - Produced from user-authored Wasm target metadata.
///
/// Output:
/// - Stable Wasm profile, export, world, and validation-engine metadata.
///
/// Transformation:
/// - Records the target contract without enabling Wasm byte emission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectWasmTarget {
    pub profile: ProjectWasmProfile,
    pub exports: Vec<String>,
    pub bridge: Option<String>,
    pub capabilities: Vec<String>,
    pub world: Option<String>,
    pub validation_engine: Option<String>,
}

/// Supported reserved WebAssembly manifest profiles.
///
/// Inputs:
/// - Produced from `[target.wasm] profile`.
///
/// Output:
/// - Typed Wasm target profile marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectWasmProfile {
    Core,
    Browser,
    Component,
}

impl ProjectWasmProfile {
    /// Returns the manifest spelling for the Wasm profile.
    pub fn as_str(self) -> &'static str {
        match self {
            ProjectWasmProfile::Core => "core",
            ProjectWasmProfile::Browser => "browser",
            ProjectWasmProfile::Component => "component",
        }
    }
}

/// Parsed WASI target reservation from `[target.wasi]`.
///
/// Inputs:
/// - Produced from user-authored WASI target metadata.
///
/// Output:
/// - Stable WASI profile, world, capability, and validation-engine metadata.
///
/// Transformation:
/// - Records the target contract without enabling WASI component emission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectWasiTarget {
    pub profile: ProjectWasiProfile,
    pub world: Option<String>,
    pub capabilities: Vec<String>,
    pub validation_engine: Option<String>,
}

/// Supported reserved WASI manifest profiles.
///
/// Inputs:
/// - Produced from `[target.wasi] profile`.
///
/// Output:
/// - Typed WASI target profile marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectWasiProfile {
    Cli,
    Http,
    Worker,
}

impl ProjectWasiProfile {
    /// Returns the manifest spelling for the WASI profile.
    pub fn as_str(self) -> &'static str {
        match self {
            ProjectWasiProfile::Cli => "cli",
            ProjectWasiProfile::Http => "http",
            ProjectWasiProfile::Worker => "worker",
        }
    }
}

/// Parsed Terlan-owned web asset configuration from `[web.assets]`.
///
/// Inputs:
/// - Produced from user-authored `terlan.toml`.
///
/// Output:
/// - Stable web asset configuration for browser packaging.
///
/// Transformation:
/// - Keeps the user-facing asset shape independent from Rsbuild/Rspack config
///   while preserving enough metadata for later packaging translation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectWebAssets {
    pub directory: String,
    pub public_path: Option<String>,
    pub inline_limit: Option<u64>,
    pub rsbuild_config: Option<String>,
    pub html_template: Option<String>,
    pub styles: Vec<String>,
}

/// Parsed server deployment profile from `[server]`.
///
/// Inputs:
/// - Produced from user-authored `terlan.toml`.
///
/// Output:
/// - Stable deployment profile for validating production-unsafe defaults.
///
/// Transformation:
/// - Narrows profile text to explicit lifecycle environments so production
///   checks do not depend on unchecked strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectServerProfile {
    Development,
    Test,
    Staging,
    Production,
}

/// Parsed Rust native helper metadata from `[native.rust]`.
///
/// Inputs:
/// - Produced from a package manifest that declares a Rust native adapter.
///
/// Output:
/// - Stable helper discovery metadata for package build artifacts.
///
/// Transformation:
/// - Records the Rust crate directory and VM helper executable contract
///   without building Cargo targets or mutating the host environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectNativeRust {
    pub crate_name: String,
    pub path: String,
    pub helper: String,
    pub helper_env: String,
    pub features: Vec<String>,
}

/// Parsed project dependency metadata.
///
/// Inputs:
/// - Produced from `[dependencies]` or `[target.<name>.dependencies]` manifest
///   entries.
///
/// Output:
/// - Typed dependency metadata for future dependency-closure and target-adapter
///   validation.
///
/// Transformation:
/// - Keeps the manifest alias, dependency scope, and source kind without
///   fetching, resolving, linking, or packaging the dependency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDependency {
    pub alias: String,
    pub scope: ProjectDependencyScope,
    pub source: ProjectDependencySource,
}

/// Scope where a project dependency applies.
///
/// Inputs:
/// - Produced from the manifest dependency section name.
///
/// Output:
/// - Portable/local dependency scope or target-specific dependency scope.
///
/// Transformation:
/// - Separates local Terlan package dependencies from target ecosystem
///   dependency metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectDependencyScope {
    Local,
    Target(ProjectTarget),
}

/// Target namespace for target-scoped dependency metadata.
///
/// Inputs:
/// - Produced from `[target.<name>.dependencies]` section names.
///
/// Output:
/// - Known target namespace.
///
/// Transformation:
/// - Narrows manifest target names to package metadata scopes currently
///   recognized by the compiler roadmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectTarget {
    Js,
    Rust,
}

/// Parsed dependency source kind.
///
/// Inputs:
/// - Produced from one inline dependency table.
///
/// Output:
/// - Source-specific dependency metadata.
///
/// Transformation:
/// - Preserves `path`, `git`, `npm`, and `cargo` dependency source
///   kinds without performing dependency resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectDependencySource {
    Path {
        path: String,
    },
    Git {
        url: String,
        rev: String,
    },
    Registry {
        registry: String,
        version: String,
    },
    Npm {
        package: String,
        version: String,
        integrity: Option<String>,
    },
    Cargo {
        package: String,
        version: String,
        integrity: Option<String>,
        features: Vec<String>,
    },
}
