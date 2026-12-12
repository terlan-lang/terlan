//! Local concurrency queries share the execution owner's process budget.

use std::env;
use std::process::ExitCode;

use crate::{test_execution, DEFAULT_TEST_THREADS};

pub(super) fn main(arguments: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    match local_library_shard_jobs(arguments) {
        Ok(count) => {
            println!("{count}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("[rust-test-suite] {error}");
            ExitCode::from(2)
        }
    }
}

pub(super) fn test_thread_count(value: Option<std::ffi::OsString>) -> usize {
    value
        .and_then(|value| value.into_string().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|threads| *threads > 0)
        .unwrap_or(DEFAULT_TEST_THREADS)
}

pub(super) fn local_library_shard_jobs(
    mut arguments: impl Iterator<Item = std::ffi::OsString>,
) -> Result<usize, &'static str> {
    if arguments.next().is_some() {
        return Err("--local-library-shard-jobs accepts no arguments");
    }
    let host_threads = std::thread::available_parallelism().map_or(1, usize::from);
    Ok(test_execution::local_shard_jobs(
        host_threads,
        test_thread_count(env::var_os("TERLAN_TEST_THREADS")),
    ))
}
