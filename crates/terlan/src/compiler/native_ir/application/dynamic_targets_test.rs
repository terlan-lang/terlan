use std::collections::{HashMap, HashSet};

use super::*;
use crate::compiler::native_ir::NativeType;

fn target(export_id: u64, source: &str) -> DynamicTargetProfile {
    DynamicTargetProfile {
        export_id,
        source: source.to_string(),
        profile: ComposedCallProfile::pure(),
    }
}

fn profile_table(profiles: &DynamicCallProfiles) -> ProfileTable {
    let mut table = ProfileTable::default();
    for (signature, entries) in profiles {
        for entry in entries {
            assert!(table.merge(
                signature,
                entry.export_id,
                || entry.source.clone(),
                entry.profile.clone()
            ));
        }
    }
    table
}

#[test]
fn indexed_restrictions_match_full_scans_after_insertions_and_updates() {
    let mut table = ProfileTable::default();
    let mut expected = DynamicCallProfiles::new();
    for ty in [NativeType::Int, NativeType::Bool, NativeType::Float] {
        let signature = DynamicCallSignature {
            parameters: vec![ty],
            result: ty,
        };
        for id in [73, 31, 37, 5, 97, 23] {
            assert!(table.merge(
                &signature,
                id,
                || format!("target{id}"),
                ComposedCallProfile::pure()
            ));
            expected
                .entry(signature.clone())
                .or_default()
                .push(target(id, &format!("target{id}")));
        }
        let mut changed = ComposedCallProfile::pure();
        changed.entries = std::sync::Arc::new(vec![37, 31]);
        assert!(table.merge(
            &signature,
            37,
            || panic!("an update must retain its source"),
            changed.clone()
        ));
        assert!(!table.merge(
            &signature,
            37,
            || panic!("a duplicate must retain its source"),
            changed.clone()
        ));
        let entries = expected.get_mut(&signature).unwrap();
        entries[2].profile = changed;
        entries.sort_by_key(|entry| entry.export_id);
    }
    assert!(matches!(table.restrict(None), Cow::Borrowed(_)));
    assert!(matches!(
        table.restrict(Some(&HashSet::new())),
        Cow::Borrowed(_)
    ));
    assert!(table.all() == &expected);
    for mask in 1..128 {
        let allowed = [5, 23, 31, 37, 73, 97, 101]
            .into_iter()
            .enumerate()
            .filter_map(|(bit, id)| (mask & (1 << bit) != 0).then_some(id))
            .collect::<HashSet<_>>();
        let mut scanned = expected.clone();
        scanned.retain(|_, targets| {
            targets.retain(|entry| allowed.contains(&entry.export_id));
            !targets.is_empty()
        });
        assert!(
            table.restrict(Some(&allowed)).as_ref() == &scanned,
            "mask {mask}"
        );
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

    let table = profile_table(&profiles);
    let restricted = table.restrict(Some(&HashSet::from([11])));

    assert_eq!(restricted[&signature].len(), 1);
    assert_eq!(restricted[&signature][0].export_id, 11);
    assert!(restricted[&signature][0].profile.continuations.is_empty());
    profile_table(&restricted)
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

    let error = profile_table(&profiles)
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
        ReturnedCallables::collect(&expression).remote,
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

    assert_eq!(
        ReturnedCallables::collect(&expression).local,
        Some("configure")
    );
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
    let targets =
        CallbackFlow::new(&candidates, &selected, &resolvers).finish(&candidates, &resolvers, &[]);
    assert!(targets.by_candidate.is_empty());
    assert_eq!(
        targets.referenced,
        HashSet::from([stable_export_id(&core.module, "read", 1)])
    );
    let selected = candidates
        .iter()
        .map(|candidate| candidate.function.name != "factory")
        .collect::<Vec<_>>();
    assert!(CallbackFlow::new(&candidates, &selected, &resolvers)
        .finish(&candidates, &resolvers, &[])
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
    let known = profile_table(&profiles);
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

#[test]
fn callback_forwarding_settles_cycles_and_long_reverse_chains() {
    let last = 20_000;
    let mut forwards = (0..last)
        .rev()
        .map(|i| ((i, 0), (i + 1, 0)))
        .collect::<Vec<_>>();
    forwards.extend([
        ((last, 0), (0, 0)),
        ((last, 0), (last, 1)),
        ((last, 0), (last, 1)),
        ((0, 1), (1, 1)),
    ]);
    let mut targets = HashMap::from([
        ((0, 0), HashSet::from([1])),
        ((last, 0), HashSet::from([2])),
        ((0, 1), HashSet::from([3])),
        ((last, 1), HashSet::from([4])),
    ]);
    let mut incomplete = HashSet::new();
    propagate_targets(&mut targets, forwards, &mut incomplete);
    assert!(incomplete.is_empty());
    assert_eq!(targets[&(last, 1)], HashSet::from([1, 2, 4]));
    assert_eq!(targets[&(1, 1)], HashSet::from([3]));
    assert_eq!(targets[&(last / 2, 0)], HashSet::from([1, 2]));
}

#[test]
fn returned_callables_keep_first_matches_and_independent_factory_evidence() {
    use crate::terlan_typeck::CoreIfClause;
    let remote = |name: &str| CoreExpr::RemoteFunRef {
        module: "app.Remote".into(),
        function: name.into(),
        arity: 1,
    };
    let body = CoreExpr::If {
        clauses: [
            CoreExpr::Var("first".into()),
            remote("early"),
            CoreExpr::Var("second".into()),
            CoreExpr::Lam {
                params: vec![],
                parameter_types: vec![],
                body: Box::new(remote("deferred")),
            },
            remote("late"),
        ]
        .into_iter()
        .map(|body| CoreIfClause {
            condition: CoreExpr::Var("flag".into()),
            body,
        })
        .collect(),
    };
    let result = ReturnedCallables::collect(&body);
    assert_eq!(result.local, Some("first"));
    assert_eq!(result.remote, Some(("app.Remote", "early", 1)));
    assert!(
        matches!(result.lambda, Some((0, CoreExpr::RemoteFunRef {function, ..})) if function == "deferred")
    );
}

#[test]
fn unknown_argument_keeps_forwarded_slots_open_without_losing_known_exports() {
    let mut targets = HashMap::from([((0, 0), HashSet::from([10])), ((2, 1), HashSet::from([11]))]);
    let mut incomplete = HashSet::from([(0, 0)]);
    propagate_targets(
        &mut targets,
        vec![
            ((0, 0), (1, 0)),
            ((1, 0), (2, 0)),
            ((2, 0), (1, 0)),
            ((3, 0), (2, 1)),
        ],
        &mut incomplete,
    );
    assert_eq!(targets[&(2, 0)], HashSet::from([10]));
    assert_eq!(targets[&(2, 1)], HashSet::from([11]));
    assert_eq!(
        incomplete,
        HashSet::from([(0, 0), (1, 0), (2, 0), (3, 0), (2, 1)])
    );
}

#[test]
fn lexical_invocations_require_all_factory_exports_and_respect_shadowing() {
    use crate::terlan_typeck::{CoreIfClause, CoreLetBinding, CorePattern};
    let make = |name: &str| CoreExpr::Call {
        function: name.into(),
        args: vec![],
        type_args: vec![],
    };
    let var = |name: &str| CoreExpr::Var(name.into());
    let bind = |name: &str, value| CoreLetBinding {
        pattern: CorePattern::Var(name.into()),
        value,
    };
    let invoke = |expr| CoreExpr::FunctionCall {
        callee: Box::new(expr),
        args: vec![],
    };
    let choose = CoreExpr::If {
        clauses: [make("a"), make("b")]
            .into_iter()
            .map(|body| CoreIfClause {
                condition: var("flag"),
                body,
            })
            .collect(),
    };
    let body = CoreExpr::Let {
        bindings: vec![
            bind("cb", choose),
            bind("saved", var("cb")),
            bind("cb", var("missing")),
        ],
        body: Box::new(invoke(var("saved"))),
    };
    let resolver = HashMap::from([(("a".into(), 0), 1), (("b".into(), 0), 2)]);
    let mut scope = InvocationScope {
        resolver: &resolver,
        parameters: HashMap::new(),
        bindings: Vec::new(),
        invoked: Invocations::default(),
    };
    assert!(scope.covers(&body));
    assert_eq!(scope.invoked.factories, HashSet::from([1, 2]));
    let mut targets = CallbackTargets {
        by_candidate: HashMap::new(),
        closure_factories: HashSet::new(),
        referenced: HashSet::new(),
        invocations: HashMap::from([(0, scope.invoked)]),
        factory_exports: HashMap::from([(1, 10)]),
    };
    assert!(targets.restriction(0).is_none());
    targets.factory_exports.insert(2, 11);
    assert_eq!(*targets.restriction(0).unwrap(), HashSet::from([10, 11]));
    let unknown = CoreExpr::Let {
        bindings: vec![bind("cb", make("a")), bind("cb", var("missing"))],
        body: Box::new(invoke(var("cb"))),
    };
    let mut scope = InvocationScope {
        resolver: &resolver,
        parameters: HashMap::new(),
        bindings: Vec::new(),
        invoked: Invocations::default(),
    };
    assert!(!scope.covers(&unknown));
}
