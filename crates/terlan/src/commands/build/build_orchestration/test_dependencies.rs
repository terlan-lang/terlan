use super::*;

#[cfg(test)]
#[path = "test_dependencies_test.rs"]
mod test_dependencies_test;

/// Resolves dependency and root-package source directories for project tests.
///
/// Inputs:
/// - `project_dir`: directory containing the root package manifest.
/// - `manifest`: validated root package manifest.
///
/// Output:
/// - Dependency-first source directories using the normal build resolver.
/// - Stable package-resolution errors for missing roots, cycles, and unfetched
///   Git dependencies.
///
/// Transformation:
/// - Reuses build dependency resolution so `terlc test` observes the same
///   package graph as `terlc build` and `terlc run`.
pub(crate) fn resolve_project_test_dependencies(
    project_dir: &Path,
    manifest: &project_manifest::ProjectManifest,
) -> Result<ResolvedProjectTestDependencies, String> {
    let roots = resolve_project_build_roots(project_dir, manifest)?;
    let owned_roots = |owner: &Path| {
        roots
            .source_roots
            .iter()
            .filter(|root| root.package_dir == owner)
            .map(|root| root.path.clone())
            .collect::<Vec<_>>()
    };
    let mut native_helper_candidates = Vec::new();
    for artifact in &roots.native_artifacts {
        for (name, path) in &artifact.environment {
            native_helper_candidates.push(TestNativeHelperCandidate {
                source_roots: owned_roots(&artifact.package_dir),
                helper_env: name.clone(),
                provider: TestNativeProvider::Artifact(path.clone()),
            });
        }
    }
    for dependency in &roots.native_rust_dependencies {
        if roots.native_artifacts.iter().any(|artifact| {
            artifact.package_dir == dependency.package_dir
                && artifact
                    .environment
                    .iter()
                    .any(|(name, _)| *name == dependency.native.helper_env)
        }) {
            continue;
        }
        native_helper_candidates.push(TestNativeHelperCandidate {
            source_roots: owned_roots(&dependency.package_dir),
            helper_env: dependency.native.helper_env.clone(),
            provider: TestNativeProvider::Source(SourceHelper {
                helper: dependency.native.helper.clone(),
                features: dependency.native.features.clone(),
                crate_dir: dependency.package_dir.join(&dependency.native.path),
            }),
        });
    }
    let source_roots = roots
        .source_roots
        .into_iter()
        .map(|root| root.path)
        .collect();
    Ok(ResolvedProjectTestDependencies {
        source_roots,
        native_helper_candidates,
    })
}

/// Dependency context shared by project builds and in-process VM tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedProjectTestDependencies {
    /// Dependency-first source roots selected by normal package resolution.
    pub(crate) source_roots: Vec<PathBuf>,
    /// Verified artifacts and source helpers awaiting test closure selection.
    pub(crate) native_helper_candidates: Vec<TestNativeHelperCandidate>,
}

/// A helper can serve any source root of its owning package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TestNativeHelperCandidate {
    source_roots: Vec<PathBuf>,
    helper_env: String,
    provider: TestNativeProvider,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TestNativeProvider {
    Artifact(PathBuf),
    Source(SourceHelper),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceHelper {
    helper: String,
    features: Vec<String>,
    crate_dir: PathBuf,
}

impl TestNativeHelperCandidate {
    /// Files that bind result-cache reuse to the native provider source.
    pub(crate) fn fingerprint_paths(&self) -> Vec<PathBuf> {
        let source = match &self.provider {
            TestNativeProvider::Artifact(path) => return vec![path.clone()],
            TestNativeProvider::Source(source) => source,
        };
        let mut paths = Vec::new();
        let mut pending = vec![source.crate_dir.clone()];
        while let Some(directory) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&directory) else {
                continue;
            };
            let mut entries = entries.filter_map(Result::ok).collect::<Vec<_>>();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries.into_iter().rev() {
                let path = entry.path();
                if entry.file_name() == "target" || entry.file_name() == ".git" {
                    continue;
                }
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => pending.push(path),
                    Ok(kind) if kind.is_file() => paths.push(path),
                    _ => {}
                }
            }
        }
        paths.sort();
        paths
    }
}

/// Select both verified and source-backed helpers by the compiled source paths.
///
/// Existing source-backed binaries still pass through Cargo so its dependency
/// fingerprints refresh helpers after provider source changes. Cargo reuses an
/// unchanged helper without recompiling it.
pub(crate) fn build_reachable_test_native_helpers(
    dependencies: &[TestNativeHelperCandidate],
    reachable_files: &[&Path],
    timings: bool,
) -> Result<Vec<(String, PathBuf)>, String> {
    let mut bindings = Vec::with_capacity(dependencies.len());
    let mut reuse = NativeHelperReuse::new(dependencies.len());
    for candidate in dependencies {
        if !candidate
            .source_roots
            .iter()
            .any(|root| reachable_files.iter().any(|file| file.starts_with(root)))
        {
            reuse.skipped += 1;
            continue;
        }
        reuse.reachable += 1;
        let dependency = match &candidate.provider {
            TestNativeProvider::Artifact(path) => {
                reuse.environment += 1;
                bindings.push((candidate.helper_env.clone(), path.clone()));
                continue;
            }
            TestNativeProvider::Source(source) => source,
        };
        if let Some(path) = std::env::var_os(&candidate.helper_env) {
            let path = PathBuf::from(path);
            if !path.is_file() {
                return Err(format!(
                    "error[native_helper_unavailable]: native helper environment `{}` points at a missing file: {}",
                    candidate.helper_env,
                    path.display()
                ));
            }
            reuse.environment += 1;
            bindings.push((candidate.helper_env.clone(), path));
            continue;
        }
        let manifest_path = dependency.crate_dir.join("Cargo.toml");
        if !manifest_path.is_file() {
            return Err(format!(
                "error[native_helper_unavailable]: native helper `{}` manifest is missing: {}",
                dependency.helper,
                manifest_path.display()
            ));
        }
        let target_dir = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| dependency.crate_dir.join("target"));
        let helper_path = target_dir.join("debug").join(&dependency.helper);
        #[cfg(windows)]
        let helper_path = helper_path.with_extension("exe");
        let mut command = Command::new("cargo");
        command
            .arg("build")
            .arg("--manifest-path")
            .arg(&manifest_path)
            .arg("--bin")
            .arg(&dependency.helper);
        if timings {
            command.arg("--message-format=json-render-diagnostics");
        }
        if !dependency.features.is_empty() {
            command.arg("--features").arg(dependency.features.join(","));
        }
        let output = command.output().map_err(|error| {
            format!(
                "failed to build native helper `{}` for tests: {error}",
                dependency.helper
            )
        })?;
        if !output.status.success() {
            return Err(format!(
                "failed to build native helper `{}` for tests\nstdout:\n{}\nstderr:\n{}",
                dependency.helper,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        if timings {
            match cargo_helper_was_fresh(&output.stdout, &dependency.helper) {
                Some(true) => reuse.cargo_reused += 1,
                Some(false) => reuse.cargo_built += 1,
                None => {
                    return Err(format!(
                        "native helper `{}` Cargo build omitted its compiler artifact",
                        dependency.helper
                    ));
                }
            }
        }
        if !helper_path.is_file() {
            return Err(format!(
                "native helper `{}` was not found after Cargo build at {}",
                dependency.helper,
                helper_path.display()
            ));
        }
        bindings.push((candidate.helper_env.clone(), helper_path));
    }
    if timings {
        eprintln!("{}", reuse.line());
    }
    Ok(bindings)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct NativeHelperReuse {
    candidates: usize,
    reachable: usize,
    skipped: usize,
    environment: usize,
    cargo_reused: usize,
    cargo_built: usize,
}

impl NativeHelperReuse {
    fn new(candidates: usize) -> Self {
        Self {
            candidates,
            ..Self::default()
        }
    }

    fn line(&self) -> String {
        format!(
            "terlc native-aot: helpers: candidates={} reachable={} skipped={} environment-reused={} cargo-reused={} cargo-built={}",
            self.candidates,
            self.reachable,
            self.skipped,
            self.environment,
            self.cargo_reused,
            self.cargo_built
        )
    }
}

fn cargo_helper_was_fresh(output: &[u8], helper: &str) -> Option<bool> {
    std::str::from_utf8(output).ok()?.lines().find_map(|line| {
        let message = serde_json::from_str::<serde_json::Value>(line).ok()?;
        (message.get("reason")?.as_str()? == "compiler-artifact"
            && message.get("target")?.get("name")?.as_str()? == helper
            && message
                .get("executable")
                .is_some_and(|value| !value.is_null()))
        .then(|| message.get("fresh").and_then(serde_json::Value::as_bool))
        .flatten()
    })
}
