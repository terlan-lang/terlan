#[test]
fn command_scope_enables_frontend_and_native_timings() {
    let scope = super::scope(true);
    assert!(super::frontend_enabled());
    assert!(super::native_enabled());
    drop(scope);
}

#[test]
fn memory_fields_are_stable_for_available_and_missing_samples() {
    assert_eq!(
        super::memory_fields_for(terlan_native_planning::ProcessMemory {
            resident_bytes: Some(2_621_440),
            peak_resident_bytes: Some(5_242_880),
        }),
        "rss=2MiB peak-rss=5MiB"
    );
    assert_eq!(
        super::memory_fields_for(terlan_native_planning::ProcessMemory::default()),
        "rss=unknownMiB peak-rss=unknownMiB"
    );
    assert!(super::memory_fields().starts_with("rss="));
}
