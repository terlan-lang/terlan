//! Admission across providers, successive lowering passes and deep call chains.
use super::*;
use crate::compiler::native_ir::specialization_budget::{
    SpecializationBudget, SpecializationKind, MAX_APPLICATION_SPECIALIZATIONS,
};

#[test]
fn independent_templates_keep_separate_limits_across_passes() {
    let mut budget = SpecializationBudget::default();
    let mut cache = Specializations::default();
    for index in 0..MAX_GENERIC_SPECIALIZATIONS {
        for template in ["a.Producer.map", "a.Producer.filter", "b.Producer.map"] {
            let key = (template.into(), vec![format!("Type{index}")]);
            cache.admit("app.Client", key, &mut budget).unwrap();
        }
    }
    let count = 3 * MAX_GENERIC_SPECIALIZATIONS;
    assert_eq!(cache.len(), count);
    let names = cache.entries.values().map(String::as_str);
    let mut resumed = Specializations::resume(cache.history, names);
    for template in ["a.Producer.map", "a.Producer.filter", "b.Producer.map"] {
        let key = (template.into(), vec!["Bool".into()]);
        let err = resumed.admit("app.Client", key, &mut budget).unwrap_err();
        assert!(err.starts_with("error[native_ir.generic_budget]"));
        assert!(err.contains(&format!("Template `{template}`")));
        assert_eq!(resumed.len(), count);
        assert_eq!(budget.consumed(), count);
    }
    let key = ("a.Producer.fresh".into(), vec!["Int".into()]);
    resumed.admit("app.Client", key, &mut budget).unwrap();
    assert_eq!(budget.consumed(), count + 1);
}

#[test]
fn crossing_providers_and_passes_preserves_chain_limit() {
    let mut budget = SpecializationBudget::default();
    let mut cache = Specializations::default();
    for index in 0..MAX_GENERIC_SPECIALIZATIONS {
        if index == MAX_GENERIC_SPECIALIZATIONS / 2 {
            let names = cache.entries.values().map(String::as_str);
            let caller = cache.caller;
            cache = Specializations::resume(cache.history, names);
            cache.caller = caller;
        }
        let key = (format!("app.Provider{index}.grow"), vec!["Int".into()]);
        cache.caller = cache.admit("client", key, &mut budget).unwrap();
    }
    let key = ("app.Next.grow".into(), vec!["Int".into()]);
    let err = cache.admit("client", key, &mut budget).unwrap_err();
    assert!(err.contains("Instantiation chain is full"));
    assert_eq!(cache.len(), MAX_GENERIC_SPECIALIZATIONS);
    assert_eq!(budget.consumed(), MAX_GENERIC_SPECIALIZATIONS);
}

#[test]
fn provider_slots_cannot_bypass_the_application_ceiling() {
    let mut budget = SpecializationBudget::default();
    budget
        .reserve(
            SpecializationKind::Generic,
            "used",
            MAX_APPLICATION_SPECIALIZATIONS,
        )
        .unwrap();
    let mut cache = Specializations::default();
    let key = ("app.Next.fresh".into(), vec!["Int".into()]);
    let err = cache.admit("client", key, &mut budget).unwrap_err();
    assert!(err.starts_with("error[native_ir.application_specialization_budget]"));
    assert_eq!(cache.len(), 0);
    assert!(cache.history.templates.is_empty());
    assert_eq!(budget.consumed(), MAX_APPLICATION_SPECIALIZATIONS);
}

#[test]
fn untracked_bodies_cannot_supply_extra_capacity() {
    let mut budget = SpecializationBudget::default();
    let names: Vec<_> = (0..MAX_GENERIC_SPECIALIZATIONS)
        .map(|i| format!("$aot_generic_arbitrary_{i}"))
        .collect();
    let mut cache =
        Specializations::resume(GenericHistory::default(), names.iter().map(String::as_str));
    let key = ("org.Provider.extra".into(), vec!["Int".into()]);
    let error = cache.admit("client", key, &mut budget).unwrap_err();
    assert!(error.contains("128 earlier bodies"));
    assert_eq!(budget.consumed(), 0);
}
