use std::collections::{HashMap, HashSet};

use super::*;
use crate::compiler::native_ir::call_composition::{
    ComposedCallProfile, DynamicCallSignature, DynamicTargetProfile,
};
use crate::compiler::native_ir::NativeType;

fn target(export_id: u64, source: &str) -> DynamicTargetProfile {
    DynamicTargetProfile {
        export_id,
        source: source.to_string(),
        profile: ComposedCallProfile::pure(),
    }
}

#[test]
fn restriction_preserves_known_pure_callback_targets() {
    let signature = DynamicCallSignature {
        parameters: vec![NativeType::Int],
        result: NativeType::Bool,
    };
    let profiles = HashMap::from([(
        signature.clone(),
        vec![target(11, "pure"), target(22, "suspending")],
    )]);

    let restricted = restrict_profiles(&profiles, Some(&HashSet::from([11])));

    assert_eq!(restricted[&signature].len(), 1);
    assert_eq!(restricted[&signature][0].export_id, 11);
    assert!(restricted[&signature][0].profile.continuations.is_empty());
    validate_profiles(
        &restricted,
        Some(&HashSet::from([11])),
        "test owner",
        &HashMap::new(),
    )
    .expect("pure target remains an explicit closed-world target");
}

#[test]
fn validation_rejects_an_unprofiled_closed_world_target() {
    let signature = DynamicCallSignature {
        parameters: vec![NativeType::Int],
        result: NativeType::Bool,
    };
    let profiles = HashMap::from([(signature, vec![target(11, "known")])]);

    let error = validate_profiles(
        &profiles,
        Some(&HashSet::from([22])),
        "test owner",
        &HashMap::from([(22, "missing continuation".to_string())]),
    )
    .expect_err("missing target must fail closed");

    let error = error.to_string();
    assert!(error.contains("closure targets [22]"));
    assert!(error.contains("missing continuation"));
    assert!(error.contains("(11, \"known\")"));
}

#[test]
fn returned_remote_function_survives_callable_factory_wrappers() {
    let expression = CoreExpr::Cast {
        expr: Box::new(CoreExpr::RemoteFunRef {
            module: "validation.Callbacks".to_string(),
            function: "configure".to_string(),
            arity: 1,
        }),
        target_type: CoreType::Arrow {
            params: vec![CoreType::Int],
            return_type: Box::new(CoreType::Int),
        },
    };

    assert_eq!(
        returned_remote_function(&expression),
        Some(("validation.Callbacks", "configure", 1)),
    );
}

#[test]
fn returned_local_function_survives_callable_factory_wrappers() {
    let expression = CoreExpr::Cast {
        expr: Box::new(CoreExpr::Var("configure".to_string())),
        target_type: CoreType::Arrow {
            params: vec![CoreType::Int],
            return_type: Box::new(CoreType::Int),
        },
    };

    assert_eq!(returned_local_function(&expression), Some("configure"));
}

#[test]
fn named_factory_targets_are_profiled_without_callback_parameters() {
    use crate::compiler::native_ir::{
        source_constructor_test::checked_source_cores, stable_export_id,
    };
    let cores = checked_source_cores(&[r#"
module sample.Stored.
read(item: Int): Int -> item.
unused(item: Int): Int -> item + 1.
pub factory(): (Int) -> Int -> read.
"#]);
    let core = &cores[0];
    let candidates = core
        .functions
        .iter()
        .map(|function| Candidate { core, function })
        .collect::<Vec<_>>();
    let selected = vec![true; candidates.len()];
    let resolvers = super::super::application_resolvers(&[core], &candidates, &selected);
    let targets = callback_targets(&candidates, &selected, &resolvers);
    assert!(targets.by_candidate.is_empty());
    assert_eq!(
        targets.referenced,
        HashSet::from([stable_export_id(&core.module, "read", 1)])
    );
    let selected = candidates
        .iter()
        .map(|candidate| candidate.function.name != "factory")
        .collect::<Vec<_>>();
    assert!(callback_targets(&candidates, &selected, &resolvers)
        .referenced
        .is_empty());
}
