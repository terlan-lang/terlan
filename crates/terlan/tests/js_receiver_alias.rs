//! Generated receiver names must retain the selected declaration at each arity.

use std::fs;
use std::process::Command;

fn receiver_builder<'a>(
    root: &'a tempfile::TempDir,
    declarations: &str,
) -> impl Fn(&str) -> std::process::Output + 'a {
    let compiler = move || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_terlc"));
        command
            .current_dir(root.path())
            .env_remove("TERLAN_JS_BINDING_MANIFESTS");
        command
    };
    fs::write(root.path().join("probe.d.ts"), declarations).unwrap();
    let generated = compiler()
        .args([
            "bind",
            "typescript",
            "--input",
            "probe.d.ts",
            "--namespace",
            "fixture.sdk",
            "--out",
            "generated",
        ])
        .output()
        .unwrap();
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    fs::create_dir_all(root.path().join("src/probe")).unwrap();
    let source = root.path().join("src/probe/CheckAlias.terl");
    move |program: &str| {
        fs::write(&source, program).unwrap();
        compiler()
            .env(
                "TERLAN_JS_BINDING_MANIFESTS",
                root.path()
                    .join("generated/std/js/manifests/std_js_bindings.json"),
            )
            .args(["build", "src", "--target", "js.browser", "--out-dir", "out"])
            .output()
            .unwrap()
    }
}

fn execute(root: &tempfile::TempDir, assertions: &str) {
    let mut js =
        fs::read_to_string(root.path().join("out/js/modules/probe/CheckAlias.js")).unwrap();
    js.push_str(assertions);
    let executed = Command::new("node")
        .args(["--input-type=module", "--eval", &js])
        .output()
        .unwrap();
    assert!(
        executed.status.success(),
        "{}",
        String::from_utf8_lossy(&executed.stderr)
    );
}

#[test]
fn omitted_argument_keeps_generic_result_and_host_arity() {
    let root = tempfile::tempdir().unwrap();
    let declarations = r#"export interface Reply<T> { ok(): boolean; value(): T; }
           export interface Device<T> {
               read(flag?: boolean): Reply<T>;
               write(flag: boolean): Reply<T>;
           }"#;
    let build = receiver_builder(&root, declarations);
    let program = r#"module probe.CheckAlias.
import fixture.sdk.{Device, Reply}.
import fixture.sdk.Device.{read as fetch}.
import std.js.Unknown.{Unknown}.
pub chained(device: Device[Unknown]): Bool -> device.read().ok().
pub bound(device: Device[Unknown]): Unknown ->
    let reply = device.fetch();
    reply.value().
"#;
    let valid = build(program);
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );
    execute(
        &root,
        r#"
const device = { read(...args) {
    if (args.length !== 0) throw new Error("expected omitted flag");
    return { ok: () => true, value: () => device };
} };
if (!chained(device) || bound(device) !== device) throw new Error("lost generic result");
"#,
    );

    let invalid = build(&program.replace("device.read()", "device.write()"));
    let error = String::from_utf8_lossy(&invalid.stderr);
    assert!(!invalid.status.success());
    assert!(
        error.contains("error[type_error]") && error.contains("write"),
        "{error}"
    );
}

#[test]
fn imported_receiver_specializes_reordered_record_fields() {
    let root = tempfile::tempdir().unwrap();
    let build = receiver_builder(
        &root,
        r#"export interface Frame<T> { snapshot(): T; }
           export type Packet<Data, State> = Frame<{ data: Data; state: State }>;
           export type Contract = { state: boolean; data: string };"#,
    );
    let result = build(
        r#"module probe.CheckAlias.
import fixture.sdk.{Frame, Contract}.
import fixture.sdk.Packet.{snapshot as capture}.
pub read(value: Frame[Contract]): Bool ->
    let result = value.capture();
    result.state.
"#,
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    execute(
        &root,
        r#"
for (const state of [false, true]) {
    const frame = { snapshot() { return { state, data: "payload" }; } };
    if (read(frame) !== state) throw new Error("incorrect record field");
}
"#,
    );
}
