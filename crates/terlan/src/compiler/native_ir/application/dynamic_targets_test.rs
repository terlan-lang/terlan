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
    AvailableProfiles::new(&restricted)
        .validate(Some(&HashSet::from([11])), "test owner", &HashMap::new())
        .expect("pure target remains an explicit closed-world target");
}

#[test]
fn validation_rejects_an_unprofiled_closed_world_target() {
    let signature = DynamicCallSignature {
        parameters: vec![NativeType::Int],
        result: NativeType::Bool,
    };
    let profiles = HashMap::from([(signature, vec![target(11, "known")])]);

    let error = AvailableProfiles::new(&profiles)
        .validate(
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

#[test]
fn sparse_resolvers_preserve_imports_and_lifted_callback_visibility() {
    use crate::compiler::native_ir::source_constructor_test::checked_source_cores;
    use crate::terlan_typeck::{CoreFunctionSource, CoreImport, CoreImportKind};

    let mut cores = checked_source_cores(&[
        "module sample.Owner.\npub run(): Int -> 1.\npub local(): Int -> 2.",
        "module sample.Left.\npub named(): Int -> 3.\npub local(): Int -> 4.\nprivate_helper(): Int -> 5.",
        "module sample.Right.\npub named(): Int -> 6.\npub other(): Int -> 7.\nprivate_helper(): Int -> 8.",
        "module sample.Unrelated.\npub unused(): Int -> 9.",
    ]);
    let owner = &mut cores[0];
    for module in [
        "sample.Left",
        "sample.Left.local",
        "sample.Right.named",
        "sample.Right.named",
    ] {
        owner.imports.push(CoreImport {
            module: module.into(),
            kind: CoreImportKind::Module,
        });
    }
    let run = owner
        .functions
        .iter_mut()
        .find(|f| f.name == "run")
        .unwrap();
    run.source = Some(CoreFunctionSource {
        module: "sample.Left".into(),
        function: "original".into(),
        arity: 0,
        overload: None,
        declaration_span: None,
    });
    // Model the references that survive specialization and closure lifting.
    run.clauses[0].body.core_expr = Some(CoreExpr::Lam {
        params: vec![],
        parameter_types: vec![],
        body: Box::new(CoreExpr::Tuple(vec![
            CoreExpr::Call {
                function: "sample.Left.private_helper".into(),
                type_args: vec![],
                args: vec![],
            },
            CoreExpr::Var("sample.Right.private_helper".into()),
            CoreExpr::Var("sample.Left.named".into()),
            CoreExpr::RemoteFunRef {
                module: "sample.Right".into(),
                function: "other".into(),
                arity: 0,
            },
        ])),
    });
    let candidates = cores
        .iter()
        .flat_map(|core| {
            core.functions
                .iter()
                .map(move |function| Candidate { core, function })
        })
        .collect::<Vec<_>>();
    let modules = cores.iter().collect::<Vec<_>>();
    let mut selected = vec![true; candidates.len()];
    let resolve = |selected: &[bool]| {
        super::super::application_resolvers(&modules, &candidates, selected)
            .remove("sample.Owner")
            .unwrap()
    };
    let bindings = resolve(&selected);
    let owner_of = |name: &str| {
        bindings
            .get(&(name.into(), 0))
            .map(|&i| candidates[i].core.module.as_str())
    };
    assert_eq!(owner_of("local"), Some("sample.Owner"));
    assert_eq!(owner_of("named"), None);
    assert_eq!(owner_of("other"), None);
    assert_eq!(owner_of("sample.Right.other"), Some("sample.Right"));
    assert_eq!(owner_of("sample.Left.named"), Some("sample.Left"));
    assert_eq!(owner_of("sample.Left.private_helper"), Some("sample.Left"));
    assert_eq!(owner_of("sample.Right.private_helper"), None);
    assert_eq!(owner_of("sample.Unrelated.unused"), None);
    let left = candidates
        .iter()
        .position(|c| c.core.module == "sample.Left" && c.function.name == "named")
        .unwrap();
    selected[left] = false;
    let remaining = resolve(&selected);
    assert_eq!(
        candidates[remaining[&("named".into(), 0)]].core.module,
        "sample.Right"
    );
    assert!(!remaining.contains_key(&("sample.Left.named".into(), 0)));
}

#[test]
fn shared_target_index_preserves_profiles_across_signatures_and_reports_all_gaps() {
    let a = DynamicCallSignature {
        parameters: vec![NativeType::Bool],
        result: NativeType::Bool,
    };
    let b = DynamicCallSignature {
        parameters: vec![NativeType::Float],
        result: NativeType::Float,
    };
    let profiles = HashMap::from([
        (a, vec![target(11, "first")]),
        (b, vec![target(33, "third")]),
    ]);
    let known = AvailableProfiles::new(&profiles);
    known
        .validate(
            Some(&HashSet::from([33, 11])),
            "test owner",
            &HashMap::new(),
        )
        .unwrap();
    let error = known
        .validate(
            Some(&HashSet::from([44, 33, 22])),
            "next owner",
            &HashMap::new(),
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("closure targets [22, 44]"));
    assert!(error.contains(r#"available targets [(11, "first"), (33, "third")]"#));
}
