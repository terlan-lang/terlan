//! Serve images keep HTTP entrypoints when a project also has a CLI main.

use super::*;
use crate::CliCommand;
use std::process::ExitCode;

#[test]
fn serve_debug_paths_agree_across_discovery_and_packaging() {
    let cwd = std::env::current_dir().unwrap();
    let source = "src/app/Http.terl";
    let full = cwd.join(source);
    for root in [std::path::Path::new("."), cwd.as_path()] {
        for path in [source, full.to_str().unwrap()] {
            assert_eq!(stable_serve_debug_source_path(root, path), source);
        }
    }
    let dependency = "../shared/src/app/Http.terl";
    assert_eq!(stable_serve_debug_source_path(&cwd, dependency), dependency);
}

#[test]
fn implicit_application_entry_skips_helper_only_modules_in_both_build_modes() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("app")).unwrap();
    let helper = root.path().join("app/Helpers.terl");
    let api = root.path().join("app/Api.terl");
    fs::write(
        &helper,
        "module app.Helpers. pub type Marker. private_value(): Int -> 1.",
    )
    .unwrap();
    fs::write(&api, "module app.Api. pub value(): Int -> 7.").unwrap();
    let paths = vec![helper, api];
    for low_memory in [false, true] {
        let state = CliState {
            out_dir: root.path().join(if low_memory { "low" } else { "normal" }),
            cache_dir: Some(root.path().join("cache")),
            ..CliState::default()
        };
        crate::commands::build::source_roots::prepare_source_root_interfaces(root.path(), &state)
            .unwrap();
        if low_memory {
            super::super::low_memory::build_vm_application_artifacts(
                &paths,
                &state,
                NativeCodegenPolicy::Development,
                None,
            )
            .unwrap();
        } else {
            let modules = compile_vm_modules(&paths, &state).unwrap();
            write_vm_application_artifacts(
                modules,
                &state,
                NativeCodegenPolicy::Development,
                None,
                paths.len(),
            )
            .unwrap();
        }
        assert!(state.out_dir.join("vm/app_Api.tvm").is_file());
        assert!(!state.out_dir.join("vm/app_Helpers.tvm").exists());
    }
}

#[test]
fn generated_web_project_keeps_http_roots_beside_cli_main() {
    let temporary = crate::support::test_fs::temp_path("serve", "http_and_cli_roots");
    let project = temporary.join("serve_roots");
    fs::create_dir_all(&temporary).expect("create fixture root");
    assert_eq!(
        crate::commands::init::run(CliCommand {
            verb: Some("init".into()),
            args: vec![
                project.display().to_string(),
                "--profile".into(),
                "web".into()
            ],
        },),
        ExitCode::SUCCESS,
    );
    let web_root = project.join("_build/web");
    fs::create_dir_all(&web_root).expect("create web output");
    let compiled = compile_serve_application(
        &web_root,
        &project.join("src/serve_roots/Http.terl"),
        "serve_roots.Http",
    )
    .expect("compile HTTP image independently of the CLI main");
    assert!(compiled.image.path.is_file());
    fs::remove_dir_all(temporary).expect("clean fixture");
}
