//! Stable native test-planning facts for bounded performance diagnostics.

use std::path::PathBuf;

use crate::terlan_typeck::CoreModule;

pub(super) fn emit(enabled: bool, declarations: usize, providers: &[(String, PathBuf)]) {
    let Some(line) = facts_line(enabled, declarations, providers) else {
        return;
    };
    eprintln!("{line}");
}

pub(super) fn reachable_declarations(cores: &[CoreModule]) -> usize {
    cores
        .iter()
        .map(|core| {
            declaration_count([
                core.functions.len(),
                core.constructors.len(),
                core.types.len(),
                core.templates.len(),
                core.trait_conformances.len(),
            ])
        })
        .sum()
}

fn declaration_count(counts: [usize; 5]) -> usize {
    counts.into_iter().sum()
}

fn facts_line(
    enabled: bool,
    reachable_declarations: usize,
    providers: &[(String, PathBuf)],
) -> Option<String> {
    if !enabled {
        return None;
    }
    let mut providers = providers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>();
    providers.sort_unstable();
    providers.dedup();
    let providers = if providers.is_empty() {
        "none".to_string()
    } else {
        providers.join(",")
    };
    Some(format!(
        "terlc native-aot: planning.graph: reachable-declarations={reachable_declarations} native-providers={providers}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planning_facts_are_bounded_sorted_and_optional() {
        let providers = vec![
            ("TERLAN_Z".to_string(), PathBuf::from("z")),
            ("TERLAN_A".to_string(), PathBuf::from("a")),
            ("TERLAN_A".to_string(), PathBuf::from("duplicate")),
        ];
        assert_eq!(declaration_count([1, 2, 3, 4, 5]), 15);
        assert_eq!(reachable_declarations(&[]), 0);
        emit(false, 0, &[]);
        emit(true, 0, &[]);
        assert_eq!(facts_line(false, 15, &providers), None);
        assert_eq!(
            facts_line(true, 15, &providers).as_deref(),
            Some(
                "terlc native-aot: planning.graph: reachable-declarations=15 native-providers=TERLAN_A,TERLAN_Z"
            )
        );
        assert_eq!(
            facts_line(true, 0, &[]).as_deref(),
            Some(
                "terlc native-aot: planning.graph: reachable-declarations=0 native-providers=none"
            )
        );
        let silent = crate::compiler_timings::test::TestTiming::default();
        assert_eq!(silent.origin_ms(), None);
        assert_eq!(silent.measure("probe", || 11), 11);
        let timed = crate::compiler_timings::test::TestTiming::start(true);
        assert!(timed.origin_ms().is_some());
        assert_eq!(timed.measure("probe", || 13), 13);
    }
}
