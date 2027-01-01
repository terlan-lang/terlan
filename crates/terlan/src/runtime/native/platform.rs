//! Rust-native host identity for `std.system.Platform`.

/// Portable host fields exposed to Terlan tooling.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostPlatform {
    /// Rust target operating-system identifier.
    pub operating_system: String,
    /// Rust target architecture identifier.
    pub architecture: String,
    /// Host search-path separator.
    pub path_separator: String,
    /// Host executable suffix.
    pub executable_suffix: String,
}

/// Returns the compile-target host identity used by the current VM binary.
pub fn current() -> HostPlatform {
    HostPlatform {
        operating_system: std::env::consts::OS.to_string(),
        architecture: std::env::consts::ARCH.to_string(),
        path_separator: if cfg!(windows) { ";" } else { ":" }.to_string(),
        executable_suffix: if cfg!(windows) { ".exe" } else { "" }.to_string(),
    }
}
