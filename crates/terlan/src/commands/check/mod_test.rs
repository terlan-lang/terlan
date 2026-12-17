use std::path::{Path, PathBuf};

use super::{check_dir_phase_manifest_path, parse_check_args, run};
use crate::{CliCommand, CliState};

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_string()).collect()
}

#[test]
fn parse_check_args_accepts_source_path_only() {
    let parsed = parse_check_args(&args(&["src/app/Main.terl"])).expect("check args");

    assert_eq!(parsed, (vec!["src/app/Main.terl".to_string()], None, false));
}

#[test]
fn parse_check_args_rejects_removed_interfaces_only_option() {
    for input in [
        args(&["--interfaces-only", "src"]),
        args(&["src", "--interfaces-only", "--interfaces-only"]),
    ] {
        let error = parse_check_args(&input).expect_err("interfaces come from source");
        assert!(error.contains("--interfaces-only was removed"), "{error}");
    }
}

#[test]
fn parse_check_args_accepts_phase_manifest_path() {
    let parsed = parse_check_args(&args(&[
        "src/app/Main.terl",
        "--emit-phase-manifest",
        "_build/phase/Main.json",
    ]))
    .expect("check args");

    assert_eq!(
        parsed,
        (
            vec!["src/app/Main.terl".to_string()],
            Some(PathBuf::from("_build/phase/Main.json")),
            false
        )
    );
}

#[test]
fn parse_check_args_rejects_missing_or_duplicate_phase_manifest_path() {
    let missing = parse_check_args(&args(&["src/app/Main.terl", "--emit-phase-manifest"]))
        .expect_err("missing manifest path");
    assert_eq!(missing, "--emit-phase-manifest requires a path");

    let duplicate = parse_check_args(&args(&[
        "src/app/Main.terl",
        "--emit-phase-manifest",
        "one.json",
        "--emit-phase-manifest",
        "two.json",
    ]))
    .expect_err("duplicate manifest path");
    assert_eq!(duplicate, "duplicate --emit-phase-manifest");
}

#[test]
fn parse_check_args_requires_path_and_accepts_ordered_batch() {
    assert_eq!(
        parse_check_args(&[]).expect_err("missing path"),
        "missing path argument"
    );

    assert_eq!(
        parse_check_args(&args(&["src", "scripts/One.terls", "scripts/Two.terls"]))
            .expect("ordered paths"),
        (
            vec![
                "src".to_string(),
                "scripts/One.terls".to_string(),
                "scripts/Two.terls".to_string(),
            ],
            None,
            false,
        )
    );
}

#[test]
fn batch_check_reuses_project_graph_and_checks_only_selected_files() {
    let root = crate::support::test_fs::temp_dir("check", "project_script_batch");
    let source_root = root.join("src");
    let scripts = root.join("scripts");
    std::fs::create_dir_all(source_root.join("app")).expect("source root");
    std::fs::create_dir_all(&scripts).expect("scripts root");
    std::fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"batch-check\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = [\"src\"]\n",
    )
    .expect("project manifest");
    std::fs::write(
        source_root.join("app/Value.terl"),
        "module app.Value.\npub answer(): Int -> 42.\n",
    )
    .expect("project source");
    std::fs::write(
        source_root.join("app/Broken.terl"),
        "module app.Broken.\npub broken(): Int -> missing().\n",
    )
    .expect("unchanged invalid source");
    for name in ["One", "Two"] {
        std::fs::write(
            scripts.join(format!("{name}.terls")),
            "import app.Value.{answer}.\nassert(answer() == 42);\nUnit.\n",
        )
        .expect("project script");
    }
    let cache = root.join("cache");
    let manifests = root.join("phase");
    let result = run(
        CliCommand {
            verb: Some("check".into()),
            args: vec![
                source_root
                    .join("app/Value.terl")
                    .to_string_lossy()
                    .into_owned(),
                scripts.join("One.terls").to_string_lossy().into_owned(),
                scripts.join("Two.terls").to_string_lossy().into_owned(),
                "--emit-phase-manifest".to_string(),
                manifests.to_string_lossy().into_owned(),
            ],
        },
        CliState {
            cache_dir: Some(cache.clone()),
            ..CliState::default()
        },
    );

    assert_eq!(result, std::process::ExitCode::SUCCESS);
    assert!(manifests.join("app.Value.phase-manifest.json").is_file());
    assert!(manifests.join("One.phase-manifest.json").is_file());
    assert!(manifests.join("Two.phase-manifest.json").is_file());
    std::fs::remove_dir_all(root).expect("remove check fixture");
}

#[test]
fn single_file_check_uses_owning_project_graph() {
    let root = crate::support::test_fs::temp_dir("check", "single_project_script");
    let source_root = root.join("source");
    let scripts = root.join("scripts");
    std::fs::create_dir_all(source_root.join("app")).expect("source root");
    std::fs::create_dir_all(&scripts).expect("scripts root");
    std::fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"single-check\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = [\"source\"]\n",
    )
    .expect("project manifest");
    std::fs::write(
        source_root.join("app/Value.terl"),
        "module app.Value.\npub answer(): Int -> 42.\n",
    )
    .expect("project source");
    std::fs::write(
        source_root.join("app/Unused.terl"),
        "module app.Unused.\npub broken(: Int -> 0.\n",
    )
    .expect("unreachable invalid source");
    let script = scripts.join("ReadValue.terls");
    std::fs::write(
        &script,
        "import app.Value.\nassert(Value.answer() == 42);\nUnit.\n",
    )
    .expect("project script");

    let result = run(
        CliCommand {
            verb: Some("check".into()),
            args: vec![script.to_string_lossy().into_owned()],
        },
        CliState {
            cache_dir: Some(root.join("cache")),
            ..CliState::default()
        },
    );

    assert_eq!(result, std::process::ExitCode::SUCCESS);
    std::fs::remove_dir_all(root).expect("remove check fixture");
}

#[test]
fn batch_check_rejects_file_phase_manifest_destination() {
    let result = run(
        CliCommand {
            verb: Some("check".into()),
            args: args(&[
                "one.terl",
                "two.terl",
                "--emit-phase-manifest",
                "phase.json",
            ]),
        },
        CliState::default(),
    );

    assert_eq!(result, std::process::ExitCode::from(2));
}

#[test]
fn project_check_rejects_invalid_manifest_and_missing_source_root() {
    for (name, manifest) in [
        ("invalid_manifest", "not a manifest\n"),
        (
            "missing_source_root",
            "[package]\nname = \"missing\"\nversion = \"0.0.1\"\n\n[build]\nsource_roots = [\"absent\"]\n",
        ),
    ] {
        let root = crate::support::test_fs::temp_dir("check", name);
        std::fs::write(root.join("terlan.toml"), manifest).expect("project manifest");
        let result = run(
            CliCommand {
                verb: Some("check".into()),
                args: vec![root.to_string_lossy().into_owned()],
            },
            CliState::default(),
        );

        assert_eq!(result, std::process::ExitCode::from(1));
        std::fs::remove_dir_all(root).expect("remove check fixture");
    }
}

#[test]
fn check_dir_phase_manifest_path_uses_directory_root_for_extensionless_path() {
    assert_eq!(
        check_dir_phase_manifest_path(Path::new("_build/phase"), "app.Main"),
        PathBuf::from("_build/phase/app.Main.phase-manifest.json")
    );
}

#[test]
fn check_dir_phase_manifest_path_uses_file_stem_for_file_root() {
    assert_eq!(
        check_dir_phase_manifest_path(Path::new("_build/phase/check.json"), "app.Main"),
        PathBuf::from("_build/phase/check.app.Main.phase-manifest.json")
    );
}

#[test]
fn ordinary_directory_check_publishes_incremental_core_cache() {
    let root = crate::support::test_fs::temp_dir("check", "automatic_incremental_cache");
    // Keep the shared implementation cache inside this fixture even when
    // the temporary directory sits under another repository.
    std::fs::create_dir(root.join(".git")).expect("fixture repository");
    let source_root = root.join("src");
    std::fs::create_dir_all(source_root.join("app")).expect("source root");
    std::fs::write(
        source_root.join("app/Main.terl"),
        "module app.Main.\npub answer(): Int -> 42.\n",
    )
    .expect("source");
    let cache = root.join("cache");
    let check = || {
        run(
            CliCommand {
                verb: Some("check".into()),
                args: vec![source_root.to_string_lossy().into_owned()],
            },
            CliState {
                cache_dir: Some(cache.clone()),
                ..CliState::default()
            },
        )
    };
    assert_eq!(check(), std::process::ExitCode::SUCCESS);
    assert!(crate::commands::interface_cache::read_manifest(&cache, "app.Main").is_some());
    let checked_entries = std::fs::read_dir(root.join(".terlan/compiler-cache/checked-v2"))
        .expect("checked cache buckets")
        .flatten()
        .flat_map(|bucket| {
            std::fs::read_dir(bucket.path().join("entries"))
                .into_iter()
                .flatten()
                .flatten()
        })
        .map(|entry| entry.path().join("checked.jsonl"))
        .collect::<Vec<_>>();
    assert_eq!(checked_entries.len(), 1);
    let modified = std::fs::metadata(&checked_entries[0])
        .expect("checked payload")
        .modified()
        .expect("checked payload timestamp");
    assert_eq!(check(), std::process::ExitCode::SUCCESS);
    assert_eq!(
        std::fs::metadata(&checked_entries[0])
            .expect("unchanged checked payload")
            .modified()
            .expect("unchanged checked payload timestamp"),
        modified,
        "unchanged default checks must not republish checked CoreIR"
    );
    std::fs::remove_dir_all(root).expect("remove check fixture");
}

/// Directory scans must fingerprint the resolved implementation owner even
/// when the trait is declared after its consumers or in another package.
#[test]
fn directory_preserves_imported_trait_owner_across_unchanged_checks() {
    for external in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let deps = dir.path().join("deps");
        let cache = dir.path().join("cache");
        let roots = if external {
            vec![deps.clone()]
        } else {
            Vec::new()
        };
        let provider = if external { &deps } else { &src };
        std::fs::create_dir_all(src.join("demo")).unwrap();
        std::fs::create_dir_all(provider.join("demo")).unwrap();
        let contract = provider.join("demo/Rules.terl");
        let declaration =
            "module demo.Rules.\npub trait Validate[T] { (value: T) validate(): Bool. }.\n";
        std::fs::write(&contract, declaration).unwrap();
        let implementation = src.join("demo/Interval.terl");
        let valid = r#"module demo.Interval.
import demo.Rules.Validate.
pub struct Interval { low: Int, high: Int }.
pub impl Validate for Interval {
    (value: Interval) validate(): Bool -> value.low <= value.high.
}.
"#;
        std::fs::write(&implementation, valid).unwrap();
        std::fs::write(
            src.join("demo/Consumer.terl"),
            r#"module demo.Consumer.
import demo.Interval.Interval.
pub read(value: Interval): Int -> value.high.
"#,
        )
        .unwrap();
        let check = || {
            super::directory::run_check_dir(
                src.to_str().unwrap(),
                CliState {
                    incremental: true,
                    cache_dir: Some(cache.clone()),
                    ..CliState::default()
                },
                None,
                Some(&roots),
            )
        };
        let published = || {
            crate::commands::interface_cache::read_manifest(&cache, "demo.Interval")
                .expect("publishing the same declaration must preserve its checked manifest")
        };
        assert_eq!(check(), std::process::ExitCode::SUCCESS);
        let first = published();
        for _ in 0..2 {
            assert_eq!(check(), std::process::ExitCode::SUCCESS);
            assert_eq!(published(), first);
        }
        std::fs::write(&contract, declaration.replace("Bool", "Int")).unwrap();
        assert_ne!(check(), std::process::ExitCode::SUCCESS);
        std::fs::write(&contract, declaration).unwrap();
        assert_eq!(check(), std::process::ExitCode::SUCCESS);
        std::fs::write(
            &implementation,
            valid.replace("Validate for", "Validate[Interval] for"),
        )
        .unwrap();
        assert_ne!(check(), std::process::ExitCode::SUCCESS);
    }
}

#[test]
fn directory_preserves_bare_standard_trait_parameter_on_a_warm_check() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let cache = dir.path().join("cache");
    std::fs::create_dir_all(src.join("demo")).unwrap();
    std::fs::write(
        src.join("demo/Client.terl"),
        r#"module demo.Client.
import std.data.Json.JsonEncodable.
pub available(value: JsonEncodable): Bool -> true.
"#,
    )
    .unwrap();
    let check = || {
        assert_eq!(
            super::directory::run_check_dir(
                src.to_str().unwrap(),
                CliState {
                    incremental: true,
                    cache_dir: Some(cache.clone()),
                    ..CliState::default()
                },
                None,
                Some(&[])
            ),
            std::process::ExitCode::SUCCESS
        );
        let interface =
            crate::commands::interface_cache::read_interface(&cache, "demo.Client").unwrap();
        let manifest =
            crate::commands::interface_cache::read_manifest(&cache, "demo.Client").unwrap();
        (interface, manifest)
    };
    let first = check();
    assert_eq!(check(), first);
    assert_eq!(check(), first);
}

/// Reusing an unchanged consumer must never hide removal of its provider.
#[test]
fn directory_rechecks_after_the_last_provider_disappears() {
    for external in [false, true] {
        let root = crate::support::test_fs::temp_dir("check", "removed_provider");
        let source = root.join("src");
        let dependency = root.join("dependency");
        let provider_root = if external { &dependency } else { &source };
        std::fs::create_dir_all(source.join("demo")).unwrap();
        std::fs::create_dir_all(provider_root.join("demo")).unwrap();
        std::fs::write(source.join("demo/Consumer.terl"),
            "module demo.Consumer.\nimport demo.Provider.{answer}.\npub read(): Bool -> answer().\n").unwrap();
        let provider = provider_root.join("demo/Provider.terl");
        let valid = "module demo.Provider.\npub answer(): Bool -> true.\n";
        std::fs::write(&provider, valid).unwrap();
        let roots = if external {
            vec![dependency]
        } else {
            Vec::new()
        };
        let check = |cache: &str| {
            super::directory::run_check_dir(
                source.to_str().unwrap(),
                CliState {
                    incremental: true,
                    cache_dir: Some(root.join(cache)),
                    ..CliState::default()
                },
                None,
                Some(&roots),
            )
        };
        assert_eq!(check("warm"), std::process::ExitCode::SUCCESS);
        assert_eq!(check("warm"), std::process::ExitCode::SUCCESS);
        std::fs::remove_file(&provider).unwrap();
        assert_eq!(check("fresh"), std::process::ExitCode::from(1));
        assert_eq!(
            check("warm"),
            std::process::ExitCode::from(1),
            "external={external}"
        );
        assert_eq!(check("warm"), std::process::ExitCode::from(1));
        std::fs::write(&provider, valid).unwrap();
        assert_eq!(check("warm"), std::process::ExitCode::SUCCESS);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn selected_check_revalidates_reachable_receiver_declarations() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("src/app");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        root.path().join("terlan.toml"),
        "[package]\nname = \"check-provider\"\nversion = \"0.0.1\"\n[build]\nsource_roots = [\"src\"]\n",
    ).unwrap();
    let main = src.join("Main.terl");
    std::fs::write(
        &main,
        r#"module app.Main.
import app.Sample.{Sample}.
pub identity(value: Sample): Sample -> value.
"#,
    )
    .unwrap();
    let check = || {
        run(
            CliCommand {
                verb: Some("check".into()),
                args: vec![main.to_string_lossy().into_owned()],
            },
            CliState {
                cache_dir: Some(root.path().join("cache")),
                ..CliState::default()
            },
        )
    };
    for (reference, status) in [("Validate", 0), ("Validate[Sample]", 1), ("Validate", 0)] {
        std::fs::write(
            src.join("Sample.terl"),
            format!(
                r#"module app.Sample.
pub struct Sample {{ count: Int }}.
pub trait Validate[T] {{ (value: T) validate(): Bool. }}.
pub impl {reference} for Sample {{
    (value: Sample) validate(): Bool -> value.count > 0.
}}.
"#
            ),
        )
        .unwrap();
        assert_eq!(check(), std::process::ExitCode::from(status), "{reference}");
    }
}

#[test]
fn imported_type_conflicts_belong_only_to_resolution() {
    let root = crate::support::test_fs::temp_dir("check", "import_conflict");
    let source = root.join("src");
    let probe = source.join("probe");
    let manifests = root.join("phases");
    std::fs::create_dir_all(&probe).unwrap();
    std::fs::write(
        probe.join("Scalar.terl"),
        "module probe.Scalar.\npub type Scalar = Int.\npub from_int(value: Int): Scalar -> value.\n",
    ).unwrap();
    std::fs::write(
        probe.join("Tensor.terl"),
        "module probe.Tensor.\npub type Tensor = Int.\npub type Scalar = Float.\n",
    )
    .unwrap();
    let primary = "import probe.Scalar.{from_int as scalar_int}.";
    for (first, second) in [
        (primary, "import probe.Tensor."),
        (primary, "import probe.Tensor.{Scalar}."),
        ("import probe.Tensor.", primary),
        ("import probe.Tensor.", "import probe.Scalar."),
        ("import probe.Tensor.", "import probe.Scalar.{*}."),
        ("import probe.Tensor.", "import probe.Scalar.Scalar."),
    ] {
        let text = format!("module probe.Consumer.\n{first}\n{second}\npub value(): Int -> 1.\n");
        std::fs::write(probe.join("Consumer.terl"), &text).unwrap();
        let path = check_dir_phase_manifest_path(&manifests, "probe.Consumer");
        if path.exists() {
            std::fs::remove_file(&path).unwrap();
        }
        let status = super::directory::run_check_dir(
            source.to_str().unwrap(),
            CliState {
                cache_dir: Some(root.join("cache")),
                ..CliState::default()
            },
            Some(&manifests),
            Some(&[]),
        );
        assert_eq!(status, std::process::ExitCode::from(1), "{text}");
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let phases = manifest["phases"].as_array().unwrap();
        let phase = |name: &str| phases.iter().find(|p| p["name"] == name).unwrap();
        let errors = phase("resolve")["diagnostics"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{text}\n{phases:?}");
        let message = errors[0]["message"].as_str().unwrap();
        assert!(
            message.contains("probe.Scalar.Scalar") && message.contains("probe.Tensor.Scalar"),
            "{message}"
        );
        assert!(
            phase("typecheck")["diagnostics"]
                .as_array()
                .unwrap()
                .is_empty(),
            "{text}\n{phases:?}"
        );
        assert_eq!(phase("core")["status"], "skipped");
        assert_eq!(manifest["core_ir_hash"], 0);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn selected_results_are_retired_in_order_and_workers_stop_on_failure() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Output<'a>(usize, &'a AtomicUsize);
    impl Drop for Output<'_> {
        fn drop(&mut self) {
            self.1.fetch_sub(1, Ordering::SeqCst);
        }
    }
    for workers in [1, 2, 4] {
        for stop in [0, 5, 85] {
            let live = AtomicUsize::new(0);
            let peak = AtomicUsize::new(0);
            let mut visited = Vec::new();
            let result = super::project::check_in_order(
                85,
                workers,
                |index| {
                    let count = live.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(count, Ordering::SeqCst);
                    Output(index, &live)
                },
                |index, output| {
                    assert_eq!(output.0, index);
                    visited.push(index);
                    index != stop
                },
            )
            .unwrap();
            assert_eq!(result, stop == 85);
            assert_eq!(visited, (0..85.min(stop + 1)).collect::<Vec<_>>());
            assert_eq!(live.load(Ordering::SeqCst), 0);
            assert!(peak.load(Ordering::SeqCst) <= workers + 1);
        }
    }
}
