//! Both serving owners must observe the host timer's origin without worker access.
use crate::commands::serve::handler_cache::{
    invocation::AotHandlerInvocationStep, AotHandlerRuntime,
};
use crate::runtime::vm::{
    protocol_task_executor::{next_protocol_task_route, with_protocol_task_for_test},
    scheduler_topology::VmSchedulerId,
    ReplValue,
};
use std::{
    future::Future,
    task::{Context, Poll, Waker},
    time::Duration,
};

#[test]
fn clocks_share_host_origin_on_both_serving_owners_without_worker_or_trust() {
    if std::env::var_os("TERLAN_TEST_HOST_CLOCK").is_none() {
        let name = concat!(
            module_path!(),
            "::clocks_share_host_origin_on_both_serving_owners_without_worker_or_trust"
        );
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                name.strip_prefix("terlan::").unwrap(),
                "--nocapture",
            ])
            .env("TERLAN_TEST_HOST_CLOCK", "1")
            .env("TERLAN_TEST_AOT_CAPABILITY_PUMP", "1")
            .env_remove("TERLAN_SERVE_TRUSTED_HOST_CAPABILITIES")
            .env("TERLAN_NATIVE_WORKER", "/missing-terlan-host-clock-worker");
        let output = terlan_process_owner::ProcessControl::new(Duration::from_secs(120))
            .capture_stdout_result(&mut command, 1_048_576, |_| Ok(()))
            .unwrap();
        assert!(
            output.outcome.is_ok(),
            "{:?}\n{}",
            output.outcome,
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"));
        return;
    }
    let _origin = terlan_std_native::time::monotonic_time_ns().unwrap();
    let fixture = super::super::handler_cache_test_support::compile_native_handler_fixture(
        "host_clock_origin",
        "src/app/Clock.terl",
        "app_Clock",
        "module app.Clock. import std.time.Clock. pub check(): Int -> Clock.monotonic_time_ns().",
    );
    let runtime =
        AotHandlerRuntime::load_with_shard_count("app.Clock".into(), &fixture.image, None, 1)
            .unwrap();
    let before = terlan_std_native::time::monotonic_time_ns().unwrap();
    let route = next_protocol_task_route(VmSchedulerId::primary()).unwrap();
    let mut future = Box::pin(async {
        let mut step = runtime.begin_request_invocation("app.Clock", "check", vec![])?;
        loop {
            step = match step {
                AotHandlerInvocationStep::Complete(value) => break Ok::<_, String>(value),
                AotHandlerInvocationStep::CapabilityWaiting(wait) => {
                    wait.resume_from_worker().await?
                }
                other => panic!("unexpected clock step: {other:?}"),
            };
        }
    });
    let mut context = Context::from_waker(Waker::noop());
    let Poll::Ready(result) =
        with_protocol_task_for_test(route, || future.as_mut().poll(&mut context))
    else {
        panic!("nonblocking host clock must complete without worker dispatch");
    };
    let first = result.unwrap();
    drop(future);
    let AotHandlerInvocationStep::Complete(second) = runtime
        .begin_request_invocation("app.Clock", "check", vec![])
        .unwrap()
    else {
        panic!("shard owner must resolve its clock locally");
    };
    let after = terlan_std_native::time::monotonic_time_ns().unwrap();
    for value in [first, second] {
        let ReplValue::Int(value) = value else {
            panic!("clock must return Int")
        };
        assert!(
            (before..=after).contains(&value),
            "clock uses a different origin: {value}, host range {before}..={after}"
        );
    }
    drop(runtime);
    std::fs::remove_dir_all(fixture.root).unwrap();
}
