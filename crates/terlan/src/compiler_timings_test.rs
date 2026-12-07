#[test]
fn command_scope_enables_frontend_and_native_timings() {
    let scope = super::scope(true).expect("timing scope");
    assert!(super::frontend_enabled());
    assert!(super::native_enabled());
    drop(scope);
}

#[test]
fn resource_budget_requires_positive_bounded_values() {
    assert_eq!(super::ResourceBudget::parse(None, None, None), Ok(None));
    assert_eq!(
        super::ResourceBudget::parse(Some("15"), Some("4096"), None),
        Ok(Some(super::ResourceBudget {
            hard_timeout_seconds: Some(15),
            max_rss_mib: Some(4096),
            progress_interval_seconds: 10,
        }))
    );
    assert!(super::ResourceBudget::parse(Some("0"), None, None)
        .expect_err("zero timeout must fail")
        .contains("TERLAN_COMPILER_HARD_TIMEOUT_SECONDS"));
    assert!(super::ResourceBudget::parse(None, Some("invalid"), None)
        .expect_err("invalid RSS must fail")
        .contains("TERLAN_COMPILER_MAX_RSS_MIB"));
    assert!(super::ResourceBudget::parse(None, None, Some("0"))
        .expect_err("zero progress interval must fail")
        .contains("TERLAN_COMPILER_PROGRESS_INTERVAL_SECONDS"));
    assert!(
        super::ResourceBudget::parse(None, Some(&u64::MAX.to_string()), None)
            .expect_err("unrepresentable RSS limit must fail")
            .contains("exceeds the supported range")
    );
}

#[test]
fn resource_budget_reports_attributed_timeout_and_memory_failures() {
    let budget = super::ResourceBudget {
        hard_timeout_seconds: Some(15),
        max_rss_mib: Some(256),
        progress_interval_seconds: 10,
    };
    let below = terlan_native_planning::ProcessMemory {
        resident_bytes: Some(255 * 1_048_576),
        peak_resident_bytes: Some(255 * 1_048_576),
    };
    assert_eq!(
        super::budget_violation(budget, 14_999, below, "typecheck.after.context"),
        None
    );

    let (timeout_code, timeout) =
        super::budget_violation(budget, 15_000, below, "typecheck.after.context")
            .expect("timeout violation");
    assert_eq!(timeout_code, 124);
    assert!(timeout.contains("phase=typecheck.after.context"));
    assert!(timeout.contains("hard-timeout=15s"));

    let memory = terlan_native_planning::ProcessMemory {
        resident_bytes: Some(257 * 1_048_576),
        peak_resident_bytes: Some(300 * 1_048_576),
    };
    let memory_only = super::ResourceBudget {
        hard_timeout_seconds: None,
        ..budget
    };
    let (memory_code, diagnostic) =
        super::budget_violation(memory_only, 250, memory, "native-application.after.pruning")
            .expect("memory violation");
    assert_eq!(memory_code, 137);
    assert!(diagnostic.contains("phase=native-application.after.pruning"));
    assert!(diagnostic.contains("rss=257MiB peak-rss=300MiB"));
    assert!(diagnostic.contains("max-rss=256MiB"));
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

#[test]
fn timing_lines_are_optional_and_always_report_memory() {
    assert_eq!(
        super::timing_line(false, "terlc timing: typecheck", "body", 3, 5),
        None
    );
    let line = super::timing_line(true, "terlc native-aot: application", "closure", 13, 21)
        .expect("enabled timing line");
    assert!(line.starts_with("terlc native-aot: application.closure: +13ms total=21ms rss="));
    assert!(line.contains(" peak-rss="));
}
