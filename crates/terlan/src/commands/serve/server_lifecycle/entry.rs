use super::*;

/// Executes the `terlc serve` command after parsing compiler CLI state.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) fn run(cmd: CliCommand, state: CliState) -> ExitCode {
    let args = match parse_serve_args(&cmd.args, &state) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    handler_cache::install_source_compiler();
    // Without a standalone runtime the supervisor re-enters this binary.
    // The parent has already acquired any development dependencies.
    if std::env::var_os("TERLAN_SERVE_RUNTIME_ONLY").is_some() {
        return run_persisted(args);
    }
    report(prepare(args, manifest::validate_development_package).and_then(run_development))
}

/// Executes the compiler-free persisted-image runtime entrypoint.
pub(crate) fn run_serve_runtime(raw_args: Vec<String>) -> ExitCode {
    let args = match super::super::args::parse_serve_runtime_args(&raw_args) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    run_persisted(args)
}

fn run_persisted(args: ServeArgs) -> ExitCode {
    report(
        prepare(args, |root| {
            validate_web_package(root).map_err(ServeError::from)
        })
        .and_then(PreparedServer::run),
    )
}

pub(super) fn report(outcome: Result<ExitCode, impl std::fmt::Display>) -> ExitCode {
    outcome.unwrap_or_else(|message| {
        eprintln!("{message}");
        ExitCode::FAILURE
    })
}
