#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    if let Some(status) = terlan_process_owner::command_tree_entry() {
        return status;
    }
    let args = std::env::args().skip(1).collect();
    terlan::run_serve_runtime(args)
}
