//! Foreground process shutdown. Embedded listeners never install signal handlers.
use super::{config, observability, serve_web_package, ServeArgs};

/// Start the foreground listener and join all owners after drain or cancellation.
pub(super) fn run(
    args: &ServeArgs,
    config: &config::EffectiveServeConfig,
    telemetry: &mut observability::VmServeObservability,
) -> Result<(), String> {
    #[cfg(unix)]
    let mut signals = signal_hook::iterator::Signals::new([
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGUSR1,
    ])
    .map_err(|error| format!("error[serve.signal]: {error}"))?;
    struct Retire<'a>(&'a std::path::Path);
    impl Drop for Retire<'_> {
        fn drop(&mut self) {
            super::super::handler_cache::retire_web_root(self.0);
        }
    }
    let _retire = Retire(&args.web_root);
    let server = serve_web_package(args, config.request_timeout_ms)?;
    #[cfg(not(unix))]
    {
        let result = server.owners.join();
        telemetry.begin_shutdown("runtime-return");
        telemetry.finish_shutdown(false);
        result
    }
    #[cfg(unix)]
    {
        use super::super::handler_cache::lifecycle::handoff;
        use std::time::{Duration, Instant};
        use terlan_http_native::lifecycle::ShutdownMode;
        let mut owners = server.owners;
        let grace = Duration::from_millis(config.shutdown_grace_ms);
        let mut started = None;
        loop {
            if owners.owner_exited() {
                handoff(&args.web_root, ShutdownMode::Immediate, owners.pressure().0);
                owners.stop()?;
                return Err("error[serve.owner]: protocol scheduler exited unexpectedly".into());
            }
            for signal in signals.pending() {
                if signal == signal_hook::consts::SIGUSR1 {
                    use std::io::Write;
                    let sample = telemetry.sample_pressure(&args.web_root, &owners);
                    let _ = writeln!(std::io::stderr(), "terlc serve: pressure {sample}");
                    continue;
                }
                let name = if signal == signal_hook::consts::SIGTERM {
                    "SIGTERM"
                } else {
                    "SIGINT"
                };
                telemetry.sample_pressure(&args.web_root, &owners);
                telemetry.begin_shutdown(name);
                if started.is_some() {
                    eprintln!("terlc serve: repeated signal, cancelling remaining work");
                    handoff(&args.web_root, ShutdownMode::Immediate, owners.pressure().0);
                    let result = owners.stop();
                    telemetry.interrupt_shutdown();
                    return result;
                }
                started = Some(Instant::now());
                handoff(&args.web_root, ShutdownMode::Drain, owners.pressure().0);
                server.hub.begin_drain();
                owners.begin_drain();
                eprintln!(
                    "terlc serve: {name}, draining for up to {} ms",
                    grace.as_millis()
                );
            }
            if let Some(start) = started {
                let drained = owners.drained();
                let remaining = grace.saturating_sub(start.elapsed());
                if drained || remaining.is_zero() {
                    let result = owners.stop();
                    telemetry.finish_shutdown(!drained);
                    if drained {
                        eprintln!("terlc serve: drain complete");
                    } else {
                        eprintln!("terlc serve: grace period expired, cancelled remaining work");
                    }
                    return result;
                }
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
            } else {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
}
