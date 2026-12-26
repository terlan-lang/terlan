#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    if let Some(status) = terlan_process_owner::command_tree_entry() {
        return status;
    }
    terlan::run_cli_from_env()
}
