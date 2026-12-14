//! Linker selection for the native Linux release VM and worker.

/// Respect cross builds and toolchains with explicit link settings.
pub(crate) fn can_select_bfd(
    profile: &str,
    host: &str,
    target: &str,
    configured_linker: bool,
    rustflags: &str,
) -> bool {
    profile == "release"
        && host == target
        && target == "x86_64-unknown-linux-gnu"
        && !configured_linker
        && !rustflags.split('\x1f').any(|flag| {
            let flag = flag.strip_prefix("-C").unwrap_or(flag);
            flag.starts_with("linker")
                || flag.starts_with("link-arg")
                || flag.starts_with("link-self-contained")
                || flag.contains("crt-static")
        })
}

#[cfg(test)]
#[path = "runtime_link_test.rs"]
mod tests;
