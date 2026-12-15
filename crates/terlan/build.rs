use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

#[path = "src/build_support/runtime_link.rs"]
mod runtime_link;
#[path = "src/build_support/source_revision.rs"]
mod source_revision;

fn main() {
    emit_checked_frontend_revision();
    let mut lint_sources = Vec::new();
    collect_rust_sources(Path::new("src/commands/lint"), &mut lint_sources);
    emit_source_revision("TERLAN_LINT_REVISION_SHA256", lint_sources);
    emit_native_codegen_revision();
    emit_test_runner_revision();
    emit_native_build_policy();
    select_runtime_linker();
}

/// On GNU/Linux, BFD discards exception tables belonging to code that was
/// eliminated from the VM and worker. This keeps unwinding enabled and
/// reduces the VM prefix copied into each packaged application.
fn select_runtime_linker() {
    if !runtime_link::can_select_bfd(
        &env::var("PROFILE").unwrap_or_default(),
        &env::var("HOST").unwrap_or_default(),
        &env::var("TARGET").unwrap_or_default(),
        env::var_os("RUSTC_LINKER").is_some(),
        &env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default(),
    ) {
        return;
    }
    // Probe through the same compiler driver used by the default target.
    // Minimal toolchains may only provide the linker shipped with Rust.
    let available = std::process::Command::new("cc")
        .args(["-fuse-ld=bfd", "-Wl,--version"])
        .env("LC_ALL", "C")
        .output()
        .is_ok_and(|output| output.status.success() && output.stdout.starts_with(b"GNU ld "));
    if available {
        println!("cargo:rustc-link-arg-bin=terlan-vm=-fuse-ld=bfd");
        println!("cargo:rustc-link-arg-bin=terlan-native-worker=-fuse-ld=bfd");
    }
}

/// Binds checked-implementation caches to the compiler phases that produced
/// their syntax, HIR, type evidence, and CoreIR payloads.
fn emit_checked_frontend_revision() {
    let roots = [
        Path::new("src/compiler/syntax"),
        Path::new("../terlan-source-parser/src"),
        Path::new("../terlan-syntax-lowering/src"),
        Path::new("../terlan-generated-parser/src"),
        Path::new("../terlan-parser-generator/src"),
        Path::new("../terlan-syntax-types/src"),
        Path::new("../terlan-lexer/src"),
        Path::new("../terlan-grammar/src"),
        Path::new("src/compiler/hir"),
        Path::new("src/compiler/typeck"),
        Path::new("src/compiler/value_lifecycle"),
        Path::new("src/commands/check"),
        Path::new("src/formal_pipeline"),
        Path::new("src/validation"),
    ];
    let standalone_sources = [
        Path::new("../../docs/grammar/TERLAN_SYNTAX_SPEC.ebnf"),
        Path::new("../terlan-generated-parser/build.rs"),
        Path::new("src/commands/artifacts.rs"),
        Path::new("src/commands/interface_cache.rs"),
        Path::new("src/commands/source_layout.rs"),
        Path::new("src/commands/source_libraries.rs"),
        Path::new("src/support/library_paths.rs"),
        Path::new("src/compiler/purity.rs"),
        Path::new("src/compiler/value_lifecycle.rs"),
        Path::new("src/database_schema.rs"),
        Path::new("src/formal_pipeline.rs"),
        Path::new("src/template_inputs.rs"),
    ];
    let mut sources = standalone_sources
        .iter()
        .map(|path| path.to_path_buf())
        .collect();
    for root in roots {
        collect_rust_sources(root, &mut sources);
    }
    emit_source_revision("TERLAN_CHECKED_FRONTEND_REVISION_SHA256", sources);
}

/// Binds native-cache identities to dependency resolution and compile policy.
///
/// The source revision alone is insufficient: Cargo features can remove or add
/// backend/runtime code without changing a source byte, and a lockfile update
/// can change code emitted by a compiler dependency.
fn emit_native_build_policy() {
    let lockfile = Path::new("../../Cargo.lock");
    println!("cargo:rerun-if-changed={}", lockfile.display());
    let lockfile_bytes = fs::read(lockfile).unwrap_or_else(|error| {
        panic!("read workspace lockfile `{}`: {error}", lockfile.display())
    });
    let mut features = env::vars()
        .filter_map(|(name, value)| {
            name.strip_prefix("CARGO_FEATURE_")
                .map(|feature| format!("{feature}={value}"))
        })
        .collect::<Vec<_>>();
    features.sort();

    let mut digest = Sha256::new();
    digest.update(b"terlan-native-build-policy-v1\0");
    digest.update(env::var("PROFILE").unwrap_or_default().as_bytes());
    digest.update(b"\0");
    digest.update(env::var("TARGET").unwrap_or_default().as_bytes());
    digest.update(b"\0");
    for feature in features {
        digest.update(feature.as_bytes());
        digest.update(b"\0");
    }
    digest.update(Sha256::digest(lockfile_bytes));
    let identity = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    println!("cargo:rustc-env=TERLAN_NATIVE_BUILD_POLICY_SHA256={identity}");
}

/// Binds native-object cache identities to the compiler implementation that
/// emitted them. Package and Cranelift versions alone cannot distinguish dirty
/// or unversioned code-generator changes during compiler development.
fn emit_native_codegen_revision() {
    let roots = [
        Path::new("src/compiler/native_ir"),
        Path::new("src/commands/build/vm_artifact"),
        Path::new("src/runtime/native_image"),
    ];
    let mut sources = Vec::new();
    for root in roots {
        collect_rust_sources(root, &mut sources);
    }
    emit_source_revision("TERLAN_NATIVE_CODEGEN_REVISION_SHA256", sources);
}

/// Binds successful test-result reuse to the runner and VM implementation.
fn emit_test_runner_revision() {
    let roots = [Path::new("src/commands/test"), Path::new("src/runtime/vm")];
    let mut sources = Vec::new();
    for root in roots {
        collect_rust_sources(root, &mut sources);
    }
    emit_source_revision("TERLAN_TEST_RUNNER_REVISION_SHA256", sources);
}

/// Emits a deterministic content identity for one compiler source closure.
fn emit_source_revision(environment_name: &str, mut sources: Vec<PathBuf>) {
    sources.sort();
    let mut digest = Sha256::new();
    for path in sources {
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = fs::read(&path).unwrap_or_else(|error| {
            panic!("read native codegen source `{}`: {error}", path.display())
        });
        let name = path.to_string_lossy();
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name.as_bytes());
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    let revision = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    println!("cargo:rustc-env={environment_name}={revision}");
}

fn collect_rust_sources(root: &Path, output: &mut Vec<PathBuf>) {
    let mut entries = fs::read_dir(root)
        .unwrap_or_else(|error| {
            panic!(
                "read native codegen directory `{}`: {error}",
                root.display()
            )
        })
        .map(|entry| entry.expect("read native codegen directory entry").path())
        .collect::<Vec<_>>();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_rust_sources(&path, output);
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("rs")
            && !source_revision::is_test_only_rust_source(&path)
        {
            output.push(path);
        }
    }
}
