//! Tests for complete compiler-private checked implementation reuse.

use std::fs;
use std::path::Path;

use crate::commands::build::source_roots::prepare_source_root_interfaces;
use crate::support::test_fs;
use crate::validation::target_profile::TargetProfileCheckOptions;
use crate::CliState;

use super::checked_cache::{
    checked_cache_file_for_test, load_checked_implementation, shared_checked_cache_root,
};
use super::compile::{compile_vm_module, CompiledVmModule};

/// Compiles one fixture through the VM checked-artifact frontend.
///
/// Inputs:
/// - `path`: fixture implementation source path.
/// - `state`: incremental compiler state shared by the fixture.
///
/// Output:
/// - Checked module result or the stable build error.
///
/// Transformation:
/// - Converts the test path to the command's UTF-8 path representation and
///   invokes the exact production compilation path.
pub(super) fn compile_fixture_module(
    path: &Path,
    state: &CliState,
) -> Result<CompiledVmModule, super::super::BuildOneError> {
    compile_vm_module(&path.to_string_lossy(), state)
}

/// A sibling interface remains authoritative after implementation cache reuse.
#[test]
fn interface_first_checked_cache_rejects_changed_contract_without_source_changes() {
    let fixture = CheckedCacheFixture::new("interface_contract_invalidation");
    let contract = fixture.dependency.with_extension("terli");
    fs::write(&contract, "module app.Dependency. pub value(): Int.").unwrap();
    fixture.prepare_interfaces();
    assert!(!fixture.compile_dependency().checked_cache_reused);
    assert!(fixture.compile_dependency().checked_cache_reused);
    fs::write(&contract, "module app.Dependency. pub value(): String.").unwrap();
    assert!(compile_fixture_module(&fixture.dependency, &fixture.state).is_err());
    fixture.remove();
}

#[test]
fn interface_first_backend_exports_hide_helpers_on_fresh_and_cached_compilation() {
    let fixture = CheckedCacheFixture::new("interface_backend_visibility");
    fixture.write_dependency(
        "module app.Dependency. pub value(): Int -> helper(). pub helper(): Int -> 7.",
    );
    let contract = fixture.dependency.with_extension("terli");
    fs::write(&contract, "module app.Dependency. pub value(): Int.").unwrap();
    fixture.prepare_interfaces();
    for reused in [false, true] {
        let compiled = fixture.compile_dependency();
        assert_eq!(compiled.checked_cache_reused, reused);
        let core = compiled.compiled.core;
        assert!(core
            .functions
            .iter()
            .any(|function| function.name == "helper" && !function.public));
        assert!(!core.exports.iter().any(|export| export.name == "helper"));
        assert!(!core
            .interface
            .to_terlan_interface_text()
            .contains("pub helper"));
    }
    fs::write(
        &contract,
        "module app.Dependency. pub value(): Int. pub helper(): Int.",
    )
    .unwrap();
    let compiled = fixture.compile_dependency();
    assert!(compiled
        .compiled
        .core
        .functions
        .iter()
        .any(|function| function.name == "helper" && function.public));
    fixture.remove();
}

#[test]
fn interface_first_backend_summaries_hide_extra_constructors_constants_and_traits() {
    let fixture = CheckedCacheFixture::new("interface_complete_surface");
    fixture.write_dependency("module app.Dependency. pub const HIDDEN: Int = 7. pub struct Extra { value: Int }. pub constructor Extra { (value: Int): Extra -> Extra { value: value } }. pub trait Hidden[T] { identity(value: T): T. }. pub value(): Int -> HIDDEN.");
    fs::write(
        fixture.dependency.with_extension("terli"),
        "module app.Dependency. pub value(): Int.",
    )
    .unwrap();
    fixture.prepare_interfaces();
    for reused in [false, true] {
        let compiled = fixture.compile_dependency();
        assert_eq!(compiled.checked_cache_reused, reused);
        assert!(compiled
            .compiled
            .core
            .constructors
            .iter()
            .all(|constructor| !constructor.public));
        assert!(!compiled
            .compiled
            .core
            .exports
            .iter()
            .any(|export| export.name == "Extra"));
        let summary = compiled.compiled.core.interface.to_terlan_interface_text();
        assert!(
            !summary.contains("pub constructor")
                && !summary.contains("pub const")
                && !summary.contains("pub trait"),
            "{summary}"
        );
    }
    fixture.remove();
}

#[test]
fn interface_first_checked_consumers_revalidate_dependency_contracts() {
    let fixture = CheckedCacheFixture::new("interface_dependency_validation");
    let contract = fixture.dependency.with_extension("terli");
    fs::write(&contract, "module app.Dependency. pub value(): Int.").unwrap();
    fixture.prepare_interfaces();
    assert!(!fixture.compile_main().checked_cache_reused);
    assert!(fixture.compile_main().checked_cache_reused);
    // The callable signature is unchanged. An invalid additional declaration
    // must still invalidate the consumer's previously checked dependency graph.
    fs::write(
        &contract,
        "module app.Dependency. pub value(): Int. pub invalid(): Missing.",
    )
    .unwrap();
    assert!(compile_fixture_module(&fixture.main, &fixture.state).is_err());
    fixture.remove();
}

#[test]
fn interface_first_checked_consumers_track_qualified_type_representation_changes() {
    let fixture = CheckedCacheFixture::new("qualified_type_representation_invalidation");
    fixture.write_dependency("module app.Dependency. pub type Value = Int. pub value(): Int -> 1.");
    fs::write(
        &fixture.main,
        "module app.Main. pub main(): app.Dependency.Value -> 1.",
    )
    .unwrap();
    let contract = fixture.dependency.with_extension("terli");
    fs::write(
        &contract,
        "module app.Dependency. pub type Value = Int. pub value(): Int.",
    )
    .unwrap();
    fixture.prepare_interfaces();
    assert!(!fixture.compile_main().checked_cache_reused);
    assert!(fixture.compile_main().checked_cache_reused);
    // Both declarations are valid. The changed transparent representation
    // invalidates the consumer's previously admitted return expression.
    fs::write(
        &contract,
        "module app.Dependency. pub type Value = String. pub value(): Int.",
    )
    .unwrap();
    assert!(compile_fixture_module(&fixture.main, &fixture.state).is_err());
    fixture.remove();
}

/// Proves no-op and body-only builds reuse complete checked implementations.
#[test]
fn checked_cache_reuses_unchanged_dependency_implementations() {
    let fixture = CheckedCacheFixture::new("reuse_and_dependency_invalidation");
    fixture.prepare_interfaces();
    assert!(!fixture.compile_dependency().checked_cache_reused);
    assert!(!fixture.compile_main().checked_cache_reused);

    fixture.prepare_interfaces();
    assert!(fixture.compile_dependency().checked_cache_reused);
    assert!(fixture.compile_main().checked_cache_reused);

    fixture.write_dependency("module app.Dependency.\n\npub value(): Int -> 2.\n");
    fixture.prepare_interfaces();
    assert!(!fixture.compile_dependency().checked_cache_reused);
    assert!(
        fixture.compile_main().checked_cache_reused,
        "private dependency body changes must preserve consumer checked bodies"
    );

    fixture.write_dependency(
        "module app.Dependency.\n\npub value(): Int -> 2.\npub extra(): Int -> 3.\n",
    );
    fixture.prepare_interfaces();
    assert!(!fixture.compile_dependency().checked_cache_reused);
    assert!(
        !fixture.compile_main().checked_cache_reused,
        "public dependency interface changes must invalidate consumers"
    );
    fixture.remove();
}

/// Cache hits revalidate the caller's target-profile options.
#[test]
fn checked_cache_revalidates_target_validation_options() {
    let fixture = CheckedCacheFixture::new("target_validation_options");
    fixture.prepare_interfaces();
    assert!(!fixture.compile_dependency().checked_cache_reused);
    let source = fs::read_to_string(&fixture.dependency).expect("dependency source");
    let path = fixture.dependency.to_string_lossy();
    let test_options = TargetProfileCheckOptions {
        allow_asset_imports: true,
        allow_rust_backed_std_modules: true,
    };
    assert!(
        load_checked_implementation(&path, &source, &fixture.state, test_options, None)
            .expect("load revalidated test cache")
            .is_some(),
        "compatible target options should reuse checked CoreIR after revalidation"
    );
    assert!(fixture.compile_dependency().checked_cache_reused);
    fixture.remove();
}

/// Dependency CoreIR is shared across package-local caches in one workspace.
#[test]
fn checked_cache_reuses_dependencies_across_workspace_packages() {
    let fixture = CheckedCacheFixture::new("workspace_dependency_reuse");
    fs::create_dir_all(fixture.root.join(".git")).expect("workspace marker");
    fixture.prepare_interfaces();
    assert!(!fixture.compile_dependency().checked_cache_reused);

    let consumer_cache = fixture.root.join("consumer/.terlan");
    let consumer_state = CliState {
        cache_dir: Some(consumer_cache),
        ..fixture.state.clone()
    };
    prepare_source_root_interfaces(&fixture.source_root, &consumer_state)
        .expect("prepare consumer interfaces");
    let compiled = compile_fixture_module(&fixture.dependency, &consumer_state)
        .expect("compile dependency from consumer cache");
    assert!(
        compiled.checked_cache_reused,
        "unchanged dependency must reuse the workspace checked payload"
    );
    fixture.remove();
}

/// A path dependency owns its checked artifact independently of its consumer.
#[test]
fn checked_cache_reuses_dependency_across_repository_boundaries() {
    let fixture = CheckedCacheFixture::new("repository_dependency_reuse");
    fs::create_dir_all(fixture.root.join(".git")).expect("provider repository marker");
    fixture.prepare_interfaces();
    assert!(!fixture.compile_dependency().checked_cache_reused);

    let consumer_root = fixture.root.with_extension("consumer");
    fs::create_dir_all(consumer_root.join(".git")).expect("consumer repository marker");
    let consumer_state = CliState {
        cache_dir: Some(consumer_root.join(".terlan")),
        out_dir: consumer_root.join("build"),
        ..fixture.state.clone()
    };
    prepare_source_root_interfaces(&fixture.source_root, &consumer_state)
        .expect("prepare consumer interfaces");
    let compiled = compile_fixture_module(&fixture.dependency, &consumer_state)
        .expect("compile dependency from separate consumer repository");
    assert!(
        compiled.checked_cache_reused,
        "consumer must reuse the artifact owned by the dependency repository"
    );

    fs::remove_dir_all(consumer_root).expect("remove consumer repository");
    fixture.remove();
}

/// Immutable fetched packages share artifacts outside their Git checkout.
#[test]
fn checked_cache_uses_the_consumer_cache_for_fetched_packages() {
    let fixture = CheckedCacheFixture::new("immutable_fetched_package");
    let package_cache = fixture.root.join("consumer/.terlan");
    let repository = package_cache.join("packages/git/revision");
    let source = repository.join("src/provider/Value.terl");
    fs::create_dir_all(repository.join(".git")).expect("package repository marker");
    fs::create_dir_all(source.parent().expect("source parent")).expect("package source root");

    assert_eq!(
        shared_checked_cache_root(&fixture.cache, &source),
        package_cache.join("compiler-cache")
    );
    fixture.remove();
}

/// Proves poisoned and interface-only entries cannot execute as implementations.
#[test]
fn checked_cache_rejects_poisoned_or_missing_implementation_payloads() {
    let fixture = CheckedCacheFixture::new("poisoned_checked_payload");
    fixture.prepare_interfaces();
    assert!(!fixture.compile_dependency().checked_cache_reused);
    let source = fs::read_to_string(&fixture.dependency).expect("read dependency source");
    let checked_file = checked_cache_file_for_test(&fixture.dependency, &source, &fixture.state)
        .expect("resolve checked cache payload");

    fs::write(&checked_file, b"not checked CoreIR").expect("poison checked payload");
    assert!(!fixture.compile_dependency().checked_cache_reused);
    assert!(fixture.compile_dependency().checked_cache_reused);

    let hostile_depth = format!(
        "{}0{}",
        "[".repeat(crate::support::MAX_JSON_NESTING_DEPTH + 1),
        "]".repeat(crate::support::MAX_JSON_NESTING_DEPTH + 1)
    );
    fs::write(&checked_file, hostile_depth).expect("write hostile-depth checked payload");
    assert!(!fixture.compile_dependency().checked_cache_reused);
    assert!(fixture.compile_dependency().checked_cache_reused);

    fs::remove_file(&checked_file).expect("remove checked implementation payload");
    assert!(
        crate::commands::interface_cache::read_interface(&fixture.cache, "app.Dependency")
            .is_some()
    );
    assert!(
        crate::commands::interface_cache::read_manifest(&fixture.cache, "app.Dependency").is_some()
    );
    assert!(
        !fixture.compile_dependency().checked_cache_reused,
        "interface summaries must never serve as executable implementations"
    );
    assert!(fixture.compile_dependency().checked_cache_reused);
    fixture.remove();
}

/// Proves a direct incremental file build can publish into a cold cache root.
#[test]
fn checked_cache_publisher_creates_missing_cache_root() {
    let fixture = CheckedCacheFixture::new("cold_cache_root");
    assert!(!fixture.cache.exists());

    assert!(!fixture.compile_dependency().checked_cache_reused);
    assert!(
        crate::commands::interface_cache::read_manifest(&fixture.cache, "app.Dependency").is_some()
    );
    assert!(fixture.compile_dependency().checked_cache_reused);
    fixture.remove();
}

#[test]
fn checked_cache_retention_preserves_the_current_reader_under_entry_pressure() {
    use super::artifact_cache_retention::{Budget, CacheFamily, RetainedCache};
    use std::collections::BTreeSet;

    let fixture = CheckedCacheFixture::new("retention_entry_pressure");
    fixture.prepare_interfaces();
    assert!(!fixture.compile_dependency().checked_cache_reused);
    let source = fs::read_to_string(&fixture.dependency).unwrap();
    let checked =
        checked_cache_file_for_test(&fixture.dependency, &source, &fixture.state).unwrap();
    let generation = checked.parent().unwrap();
    let entries = generation.parent().unwrap();
    let bucket = entries.parent().unwrap();
    let prefix = bucket.file_name().unwrap().to_str().unwrap();
    let keys = (0..256)
        .map(|value| format!("{prefix}{value:063x}"))
        .collect::<BTreeSet<_>>();
    let cache = RetainedCache::open(
        bucket,
        CacheFamily::CheckedImplementations,
        keys.clone(),
        Budget {
            entries: 512,
            ..Budget::default()
        },
    )
    .unwrap();
    for key in keys {
        cache
            .publish(
                &key,
                "checked.json",
                b"obsolete serialized implementation",
                b"obsolete manifest",
            )
            .unwrap();
    }
    drop(cache);
    assert_eq!(fs::read_dir(entries).unwrap().count(), 257);
    assert!(fixture.compile_dependency().checked_cache_reused);
    assert!(checked.is_file());
    assert_eq!(fs::read_dir(entries).unwrap().count(), 256);
    fixture.remove();
}

#[test]
fn checked_cache_retention_errors_are_not_silently_reclassified_as_misses() {
    let fixture = CheckedCacheFixture::new("retention_unowned_file");
    assert!(!fixture.compile_dependency().checked_cache_reused);
    let source = fs::read_to_string(&fixture.dependency).unwrap();
    let checked =
        checked_cache_file_for_test(&fixture.dependency, &source, &fixture.state).unwrap();
    let unowned = checked.parent().unwrap().join("source.terl");
    fs::write(&unowned, b"do not adopt this source").unwrap();
    let result = compile_fixture_module(&fixture.dependency, &fixture.state);
    assert!(
        matches!(result, Err(super::super::BuildOneError::Message(message)) if message.contains("build.cache.retention"))
    );
    assert_eq!(fs::read(unowned).unwrap(), b"do not adopt this source");
    fixture.remove();
}

#[test]
fn checked_cache_does_not_adopt_legacy_unleased_storage() {
    let fixture = CheckedCacheFixture::new("retention_legacy_namespace");
    let legacy = fixture.cache.join("checked");
    fs::create_dir_all(&legacy).unwrap();
    let unrelated = legacy.join("source.terl");
    fs::write(&unrelated, b"old compiler owns this namespace").unwrap();
    assert!(!fixture.compile_dependency().checked_cache_reused);
    assert!(fixture.compile_dependency().checked_cache_reused);
    assert_eq!(
        fs::read(unrelated).unwrap(),
        b"old compiler owns this namespace"
    );
    fixture.remove();
}

/// Complete two-module checked-cache fixture.
struct CheckedCacheFixture {
    /// Temporary fixture root removed after each test.
    root: std::path::PathBuf,
    /// Source root passed through the interface preparation stage.
    source_root: std::path::PathBuf,
    /// Dependency implementation edited by invalidation tests.
    dependency: std::path::PathBuf,
    /// Consumer implementation whose dependency hashes are validated.
    main: std::path::PathBuf,
    /// Compiler-private cache root inspected by corruption tests.
    cache: std::path::PathBuf,
    /// Incremental compiler configuration shared by fixture operations.
    state: CliState,
}

impl CheckedCacheFixture {
    /// Creates one isolated dependency and consumer project.
    fn new(name: &str) -> Self {
        let root = test_fs::temp_dir("checked_implementation_cache", name);
        let source_root = root.join("src");
        let module_dir = source_root.join("app");
        let dependency = module_dir.join("Dependency.terl");
        let main = module_dir.join("Main.terl");
        let cache = root.join("cache");
        fs::create_dir_all(&module_dir).expect("create module fixture directory");
        fs::write(
            &dependency,
            "module app.Dependency.\n\npub value(): Int -> 1.\n",
        )
        .expect("write dependency fixture");
        fs::write(
            &main,
            "module app.Main.\n\nimport app.Dependency.{value}.\n\npub main(): Int -> value().\n",
        )
        .expect("write consumer fixture");
        let state = CliState {
            incremental: true,
            cache_dir: Some(cache.clone()),
            out_dir: root.join("build"),
            ..CliState::default()
        };
        Self {
            root,
            source_root,
            dependency,
            main,
            cache,
            state,
        }
    }

    /// Prepares project-local interface summaries using production logic.
    fn prepare_interfaces(&self) {
        prepare_source_root_interfaces(&self.source_root, &self.state)
            .expect("prepare fixture interfaces");
    }

    /// Compiles the dependency and returns its cache-observable result.
    fn compile_dependency(&self) -> CompiledVmModule {
        compile_fixture_module(&self.dependency, &self.state).expect("compile dependency fixture")
    }

    /// Compiles the consumer and returns its cache-observable result.
    fn compile_main(&self) -> CompiledVmModule {
        compile_fixture_module(&self.main, &self.state).expect("compile consumer fixture")
    }

    /// Replaces dependency source for invalidation scenarios.
    fn write_dependency(&self, source: &str) {
        fs::write(&self.dependency, source).expect("replace dependency fixture");
    }

    /// Removes the complete fixture tree.
    fn remove(self) {
        fs::remove_dir_all(self.root).expect("remove checked cache fixture");
    }
}
