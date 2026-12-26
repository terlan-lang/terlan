#![deny(unsafe_code)]

fn main() -> std::process::ExitCode {
    if let Some(status) = terlan_process_owner::command_tree_entry() {
        return status;
    }
    terlan::native_worker::run_from_env()
}
