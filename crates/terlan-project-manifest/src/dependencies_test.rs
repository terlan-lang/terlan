use super::project_manifest_test::{manifest_path, parse_project_manifest};
use super::*;

#[test]
fn project_manifest_accepts_reserved_empty_dependency_sections() {
    let parsed = parse_project_manifest(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[dependencies]\n\n[target.js.dependencies]\n\n[target.rust.dependencies]\n",
            &manifest_path(),
        )
        .expect("manifest should accept reserved dependency section boundaries");

    assert_eq!(parsed.package.name, "demo");
    assert_eq!(parsed.package.version, "0.0.1");
    assert_eq!(parsed.artifact, ProjectArtifactKind::TerlanVm);
    assert!(parsed.dependencies.is_empty());
}

#[test]
fn project_manifest_parses_package_publication_metadata() {
    let parsed = parse_project_manifest(
        "[package]\nname = \"terlan-polars\"\nversion = \"0.1.0\"\nnamespace = \"polars\"\ndescription = \"Polars DataFrames for Terlan\"\nlicense = \"MIT\"\nrepository = \"https://github.com/terlan-lang/terlan-polars\"\ncompiler = \">= 0.0.7\"\nlinks = [\"https://terlan.org\", \"https://pola.rs\"]\n",
        &manifest_path(),
    )
    .expect("manifest should accept publication metadata");

    assert_eq!(
        parsed.package.description.as_deref(),
        Some("Polars DataFrames for Terlan")
    );
    assert_eq!(parsed.package.license.as_deref(), Some("MIT"));
    assert_eq!(
        parsed.package.repository.as_deref(),
        Some("https://github.com/terlan-lang/terlan-polars")
    );
    assert_eq!(parsed.package.compiler.as_deref(), Some(">= 0.0.7"));
    assert_eq!(
        parsed.package.links,
        vec![
            "https://terlan.org".to_string(),
            "https://pola.rs".to_string()
        ]
    );
}

#[test]
fn project_manifest_rejects_empty_or_duplicate_publication_metadata() {
    let empty = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\nlicense = \"\"\n",
        &manifest_path(),
    )
    .expect_err("empty publication field should fail");
    assert!(empty.contains("[package] `license` cannot be empty"));

    let duplicate = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\nlinks = [\"https://terlan.org\", \"https://terlan.org\"]\n",
        &manifest_path(),
    )
    .expect_err("duplicate package link should fail");
    assert!(duplicate.contains("[package] `links` contains duplicate"));
}

#[test]
fn project_manifest_parses_dependency_source_metadata() {
    let parsed = parse_project_manifest(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[dependencies]\nlocal_utils = { path = \"../local_utils\" }\nremote_utils = { git = \"https://github.com/terlan-lang/utils\", rev = \"a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4\" }\n\n[target.js.dependencies]\nzod = { npm = \"zod\", version = \"3.25.0\", integrity = \"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\" }\n\n[target.rust.dependencies]\nserde = { cargo = \"serde\", version = \"1.0.0\", integrity = \"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\" }\n",
            &manifest_path(),
        )
        .expect("manifest should parse dependency metadata");

    assert_eq!(parsed.dependencies.len(), 4);
    assert_eq!(
        parsed.dependencies[0],
        ProjectDependency {
            alias: "local_utils".to_string(),
            scope: ProjectDependencyScope::Local,
            source: ProjectDependencySource::Path {
                path: "../local_utils".to_string()
            },
        }
    );
    assert_eq!(
        parsed.dependencies[1],
        ProjectDependency {
            alias: "remote_utils".to_string(),
            scope: ProjectDependencyScope::Local,
            source: ProjectDependencySource::Git {
                url: "https://github.com/terlan-lang/utils".to_string(),
                rev: "a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4".to_string()
            },
        }
    );
    assert_eq!(
        parsed.dependencies[2],
        ProjectDependency {
            alias: "zod".to_string(),
            scope: ProjectDependencyScope::Target(ProjectTarget::Js),
            source: ProjectDependencySource::Npm {
                package: "zod".to_string(),
                version: "3.25.0".to_string(),
                integrity: Some(
                    "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                        .to_string()
                )
            },
        }
    );
    assert_eq!(
        parsed.dependencies[3],
        ProjectDependency {
            alias: "serde".to_string(),
            scope: ProjectDependencyScope::Target(ProjectTarget::Rust),
            source: ProjectDependencySource::Cargo {
                package: "serde".to_string(),
                version: "1.0.0".to_string(),
                integrity: Some(
                    "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                        .to_string()
                ),
                features: Vec::new()
            },
        }
    );
}

#[test]
fn project_manifest_rejects_git_dependency_without_rev() {
    let err = parse_project_manifest(
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[dependencies]\nutils = { git = \"https://github.com/terlan-lang/utils\" }\n",
        &manifest_path(),
    )
    .expect_err("manifest should reject unpinned git dependency");

    assert!(err.contains("[dependencies] entries must use"));
    assert!(err.contains("rev"));
}

#[test]
fn project_manifest_rejects_abbreviated_or_symbolic_git_revisions() {
    for rev in ["a1b2c3d4", "main", "v0.1.0"] {
        let source = format!(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[dependencies]\nutils = {{ git = \"https://github.com/terlan-lang/utils\", rev = \"{rev}\" }}\n"
        );
        let err = parse_project_manifest(&source, &manifest_path())
            .expect_err("manifest should reject non-immutable Git revision");

        assert!(err.contains("full 40- or 64-character hexadecimal commit id"));
        assert!(err.contains(rev));
    }
}

#[test]
fn project_manifest_parses_rust_dependency_feature_metadata() {
    let parsed = parse_project_manifest(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[target.rust.dependencies]\npolars = { cargo = \"polars\", version = \"0.54.4\", features = [\"lazy\", \"csv\", \"strings\"] }\n",
            &manifest_path(),
        )
        .expect("manifest should parse Rust dependency feature metadata");

    assert_eq!(
        parsed.dependencies[0],
        ProjectDependency {
            alias: "polars".to_string(),
            scope: ProjectDependencyScope::Target(ProjectTarget::Rust),
            source: ProjectDependencySource::Cargo {
                package: "polars".to_string(),
                version: "0.54.4".to_string(),
                integrity: None,
                features: vec!["lazy".to_string(), "csv".to_string(), "strings".to_string()]
            },
        }
    );
}

#[test]
fn project_manifest_rejects_legacy_target_package_metadata() {
    let err = parse_project_manifest(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[target.other.package]\nadapter = \"custom\"\n",
            &manifest_path(),
        )
        .expect_err("manifest should reject legacy target package metadata");

    assert!(err.contains("unsupported project manifest section `target.other.package`"));
}

#[test]
fn project_manifest_rejects_unsupported_legacy_target_package_metadata() {
    let err = parse_project_manifest(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[target.other.package]\nadapter = \"custom-plugin\"\n",
            &manifest_path(),
        )
        .expect_err("manifest should reject unsupported legacy target package metadata");

    assert!(err.contains("unsupported project manifest section `target.other.package`"));
}

#[test]
fn project_manifest_rejects_registry_dependency_in_local_scope() {
    let err = parse_project_manifest(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[dependencies]\ncowboy = { hex = \"cowboy\", version = \"2.12.0\" }\n",
            &manifest_path(),
        )
        .expect_err("manifest should reject registry dependency in local scope");

    assert!(
        err.contains("[dependencies] entries must use { path = \"...\" }"),
        "{err}"
    );
}

#[test]
fn project_manifest_rejects_wrong_target_dependency_source() {
    let err = parse_project_manifest(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[target.other.dependencies]\nzod = { npm = \"zod\", version = \"3.25.0\" }\n",
            &manifest_path(),
        )
        .expect_err("manifest should reject wrong target dependency source");

    assert!(err.contains("unsupported project manifest section `target.other.dependencies`"));
}

/// Verifies target dependency entries cannot mix multiple package managers.
///
/// Inputs:
/// - A Rust-target dependency declaring both Cargo and npm source keys.
///
/// Output:
/// - Test passes when parsing returns the exact-source-shape diagnostic.
///
/// Transformation:
/// - Guards dependency resolution from accepting ambiguous cross-ecosystem
///   source metadata in one dependency entry.
#[test]
fn adversarial_project_manifest_rejects_mixed_dependency_sources() {
    let err = parse_project_manifest(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[target.rust.dependencies]\nserde = { cargo = \"serde\", npm = \"serde\", version = \"1.0.0\" }\n",
            &manifest_path(),
        )
        .expect_err("manifest should reject mixed dependency source keys");

    assert!(err.contains("{ cargo = \"...\", version = \"...\" }"));
}

#[test]
fn project_manifest_rejects_dependency_without_version() {
    let err = parse_project_manifest(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[target.rust.dependencies]\nserde = { cargo = \"serde\" }\n",
            &manifest_path(),
        )
        .expect_err("manifest should reject dependency without version");

    assert!(err.contains("{ cargo = \"...\", version = \"...\" }"));
}
