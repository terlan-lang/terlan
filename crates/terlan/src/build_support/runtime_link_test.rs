use super::can_select_bfd;

const TARGET: &str = "x86_64-unknown-linux-gnu";

#[test]
fn only_native_gnu_linux_release_builds_are_eligible() {
    assert!(can_select_bfd("release", TARGET, TARGET, false, ""));
    assert!(can_select_bfd(
        "release",
        TARGET,
        TARGET,
        false,
        "-Dwarnings"
    ));
    assert!(!can_select_bfd("debug", TARGET, TARGET, false, ""));
    for other in [
        "x86_64-unknown-linux-musl",
        "aarch64-unknown-linux-gnu",
        "x86_64-apple-darwin",
    ] {
        assert!(!can_select_bfd("release", other, TARGET, false, ""));
        assert!(!can_select_bfd("release", other, other, false, ""));
        assert!(!can_select_bfd("release", TARGET, other, false, ""));
    }
}

#[test]
fn explicit_linker_configuration_takes_precedence() {
    assert!(!can_select_bfd("release", TARGET, TARGET, true, ""));
    for flags in [
        "-Clinker=clang",
        "-C\x1flinker-features=+lld",
        "-Dwarnings\x1f-Clink-arg=-fuse-ld=mold",
        "-C\x1flink-args=-fuse-ld=gold",
        "-Clink-self-contained=yes",
        "-Ctarget-feature=+crt-static",
    ] {
        assert!(
            !can_select_bfd("release", TARGET, TARGET, false, flags),
            "{flags}"
        );
    }
}
