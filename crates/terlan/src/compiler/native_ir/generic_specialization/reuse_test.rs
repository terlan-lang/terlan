//! Differential checks against a fresh generic worklist.
use super::super::super::specialization_budget::{
    SpecializationKind, MAX_APPLICATION_SPECIALIZATIONS,
};
use super::super::{
    application_callable_templates, materialize_nominal_parameters, specialize_core,
};
use super::*;

const SOURCE: &str = "module replay. pick[T](value: T): Int -> 3. pub leaf(): Int -> 1. pub call(): Int -> pick(leaf()). pub other(): Int -> pick(2).";

fn core(source: &str) -> CoreModule {
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved)
}

fn run(
    mut core: CoreModule,
    budget: &mut SpecializationBudget,
    cache: Option<&mut RewriteCache>,
) -> Result<(Vec<CoreFunction>, usize), String> {
    let modules = std::slice::from_mut(&mut core);
    materialize_nominal_parameters(modules);
    let templates = application_callable_templates(modules);
    let mut pass = cache.and_then(|cache| cache.pass(modules, false));
    specialize_core(&mut core, &templates, budget, false, pass.as_mut())?;
    Ok((core.functions, pass.map_or(0, |pass| pass.reused)))
}

fn prime() -> RewriteCache {
    let mut cache = RewriteCache::default();
    let mut budget = SpecializationBudget::default();
    let (first, hits) = run(core(SOURCE), &mut budget, Some(&mut cache)).unwrap();
    assert_eq!(hits, 0);
    assert_eq!(budget.consumed(), 1);
    assert_eq!(first.len(), 4);
    RewriteCache::new(cache.finish())
}

#[test]
fn compressed_rewrite_misses_safely_if_corrupted() {
    let mut cache = prime();
    let encoded = cache
        .prior
        .values_mut()
        .find(|v| v.starts_with('z'))
        .unwrap();
    assert!(decode(encoded).is_some());
    encoded.pop();
    let mut budget = SpecializationBudget::default();
    let (actual, hits) = run(core(SOURCE), &mut budget, Some(&mut cache)).unwrap();
    let (clean, _) = run(core(SOURCE), &mut SpecializationBudget::default(), None).unwrap();
    assert_eq!(actual, clean);
    assert_eq!(hits, 3);
    assert_eq!(budget.consumed(), 1);
}

#[test]
fn rewrite_frames_obey_both_size_limits_and_require_one_complete_frame() {
    let tuple = "[null,[],[]]";
    assert_eq!(pack(tuple.to_owned()), tuple);
    let raw = tuple.to_owned() + &" ".repeat(MAX_ENTRY - tuple.len());
    let encoded = pack(raw.clone());
    assert!(encoded.starts_with('z'));
    assert!(decode(&encoded).is_some());
    assert!(decode(&format!("{raw} ")).is_none());
    let frame = zstd::bulk::compress(format!("{raw} ").as_bytes(), 1).unwrap();
    assert!(decode(&format!("z{}", STANDARD.encode(frame))).is_none());
    let frame = STANDARD.decode(&encoded[1..]).unwrap();
    assert!(decode(&format!("z{}", STANDARD.encode(frame.repeat(2)))).is_none());
    assert!(decode("z!!!").is_none());
    let mut cache = RewriteCache {
        bytes: MAX_REWRITES - encoded.len() - 1,
        ..Default::default()
    };
    cache.keep("a".into(), encoded);
    cache.keep("b".into(), String::new());
    assert_eq!(cache.bytes, MAX_REWRITES);
    assert_eq!(cache.finish().len(), 1);
}

#[test]
fn generic_catalog_preserves_module_and_function_order_across_workers() {
    let mut cores = (0..12)
        .map(|i| core(&SOURCE.replace("module replay.", &format!("module replay{i}."))))
        .collect::<Vec<_>>();
    cores[4].functions.clear();
    cores[8].functions.truncate(1);
    let (key, inputs) = catalog_keys(&cores, true).unwrap();
    for core in &cores {
        let expected = core
            .functions
            .iter()
            .map(|function| digest(&(&function.source, &function.clauses)).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(inputs[&core.module], expected);
    }
    assert_eq!(catalog_keys(&cores, true).unwrap().0, key);
    assert_ne!(catalog_keys(&cores, false).unwrap().0, key);
    cores.swap(1, 2);
    assert_ne!(catalog_keys(&cores, true).unwrap().0, key);
}

#[test]
fn changed_leaf_reuses_callers_and_replays_generated_bodies_in_order() {
    let input = core(&SOURCE.replace("-> 1.", "-> 4."));
    let mut budget = SpecializationBudget::default();
    let (actual, hits) = run(input.clone(), &mut budget, Some(&mut prime())).unwrap();
    let (clean, _) = run(input, &mut SpecializationBudget::default(), None).unwrap();
    assert_eq!(actual, clean);
    assert_eq!(hits, 3);
    assert_eq!(budget.consumed(), 1);
}

#[test]
fn template_implementation_and_signature_changes_invalidate_old_rewrites() {
    for source in [
        SOURCE.replace("-> 3.", "-> 5."),
        SOURCE.replace("pub other()", "other()"),
    ] {
        let input = core(&source);
        let (actual, hits) = run(
            input.clone(),
            &mut SpecializationBudget::default(),
            Some(&mut prime()),
        )
        .unwrap();
        let (clean, _) = run(input, &mut SpecializationBudget::default(), None).unwrap();
        assert_eq!(actual, clean);
        assert_eq!(hits, 0);
    }
}

#[test]
fn replay_obeys_remaining_application_budget_and_diagnostic_order() {
    let limited = |cache| {
        let mut budget = SpecializationBudget::default();
        budget
            .reserve(
                SpecializationKind::Generic,
                "prior",
                MAX_APPLICATION_SPECIALIZATIONS,
            )
            .unwrap();
        run(core(SOURCE), &mut budget, cache).unwrap_err()
    };
    let mut prior = prime();
    let error = limited(Some(&mut prior));
    assert!(error.contains("native_ir.application_specialization_budget"));
    assert_eq!(error, limited(None));
}

#[test]
fn changed_admission_order_recomputes_dependent_callers() {
    let input = core(&SOURCE.replace("pick(leaf())", "pick(true)"));
    let mut budget = SpecializationBudget::default();
    let (actual, hits) = run(input.clone(), &mut budget, Some(&mut prime())).unwrap();
    let (clean, _) = run(input, &mut SpecializationBudget::default(), None).unwrap();
    assert_eq!(actual, clean);
    assert_eq!(hits, 1);
    assert_eq!(budget.consumed(), 2);
}

#[test]
fn changing_an_ordinary_declaration_span_keeps_it_local() {
    let mut input = core(SOURCE);
    let leaf = input
        .functions
        .iter_mut()
        .find(|f| f.name == "leaf")
        .unwrap();
    let mut source = leaf.source_declaration(&input.module);
    source.declaration_span = Some(crate::terlan_syntax::span::Span::new(1, 789));
    leaf.source = Some(source);
    let (actual, hits) = run(
        input.clone(),
        &mut SpecializationBudget::default(),
        Some(&mut prime()),
    )
    .unwrap();
    let (clean, _) = run(input, &mut SpecializationBudget::default(), None).unwrap();
    assert_eq!(actual, clean);
    assert_eq!(hits, 3);
}
