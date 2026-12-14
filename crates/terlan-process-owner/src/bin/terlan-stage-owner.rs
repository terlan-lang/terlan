//! Linux lifetime and publication boundary for one self-host image build.
//! The calling shell owns the write end of stdin. It closes it on cancellation.
//! A subreaper adopts descendants even when they start independent sessions.

#![forbid(unsafe_code)]

#[cfg(target_os = "linux")]
#[path = "stage/owner.rs"]
mod owner;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    match owner::run() {
        Ok(status) => std::process::ExitCode::from(status),
        Err(error) => {
            eprintln!("self-host stage owner: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("the self-host subreaper requires Linux");
    std::process::ExitCode::FAILURE
}
