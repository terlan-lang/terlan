//! Per-module worklist for bounded generic function instantiation.

use super::super::specialization_budget::{
    GenericHistory, SpecializationBudget, SpecializationKind,
};
use super::*;
use std::time::Instant;

pub(super) fn specialize_core(
    core: &mut CoreModule,
    templates: &CallableTemplates,
    budget: &mut SpecializationBudget,
    retain_generic_templates: bool,
    mut pass: Option<&mut reuse::Pass<'_>>,
) -> Result<(), String> {
    let history = budget.generics.remove(&core.module).unwrap_or_default();
    let earlier = core
        .functions
        .iter()
        .filter(|function| function.name.starts_with("$aot_generic_"))
        .map(|function| function.name.as_str());
    let mut cache = Specializations::resume(history, earlier);
    let trace = crate::compiler_timings::native_enabled();
    let declarations = core.functions.len();
    let mut cursor = 0usize;
    while cursor < core.functions.len() {
        if function_is_generic(&core.functions[cursor]) {
            cursor += 1;
            continue;
        }
        let started = Instant::now();
        cache.caller.clone_from(&core.functions[cursor].name);
        cache
            .implementation
            .clone_from(&core.functions[cursor].trait_method);
        let specialization_count = cache.len();
        let mut generated = Vec::new();
        let key = pass
            .as_ref()
            .and_then(|pass| pass.input_key(&core.module, cursor, &core.functions[cursor]));
        // A worklist copy carries its declaration witness until its own
        // rewrite (including cache replay). It must never enter the next
        // callable catalog as another implementation.
        if cursor >= declarations {
            core.functions[cursor].trait_method = None;
        }
        if let (Some(pass), Some(key)) = (pass.as_deref_mut(), key.as_ref()) {
            if let Some(generated) = pass.restore(
                key,
                &mut core.functions[cursor],
                &core.module,
                &mut cache,
                budget,
            )? {
                core.functions.extend(generated);
                cursor += 1;
                continue;
            }
        }
        cache.reads = key.as_ref().map(|_| BTreeMap::new());
        let before = key.as_ref().map(|_| core.functions[cursor].clauses.clone());
        let expected_result = core.functions[cursor].core_return_type.clone();
        let parameter_types = core.functions[cursor]
            .params
            .iter()
            .filter_map(|parameter| {
                parameter
                    .core_ty
                    .as_ref()
                    .map(|ty| (parameter.name.clone(), ty.clone()))
            })
            .collect::<HashMap<_, _>>();
        for clause in &mut core.functions[cursor].clauses {
            if let Some(guard) = clause
                .guard
                .as_mut()
                .and_then(|guard| guard.core_expr.as_mut())
            {
                rewrite_expr(
                    guard,
                    &parameter_types,
                    templates,
                    &mut cache,
                    &mut generated,
                    &core.module,
                    budget,
                )?;
            }
            if let Some(body) = clause.body.core_expr.as_mut() {
                if let Some(expected) = &expected_result {
                    contextual_result::seed(
                        body,
                        expected,
                        &parameter_types,
                        templates,
                        &core.module,
                    );
                }
                rewrite_expr(
                    body,
                    &parameter_types,
                    templates,
                    &mut cache,
                    &mut generated,
                    &core.module,
                    budget,
                )?;
            }
        }
        if let (Some(pass), Some(key), Some(before)) = (pass.as_deref_mut(), key, before) {
            pass.record(
                key,
                &before,
                &core.functions[cursor].clauses,
                &generated,
                &cache,
            );
        }
        core.functions.extend(generated);
        if trace && started.elapsed().as_millis() >= 100 {
            eprintln!(
                "terlc native-aot: generic-specialization.{}.{}: {}ms specializations={}",
                core.module,
                cache.caller,
                started.elapsed().as_millis(),
                cache.len().saturating_sub(specialization_count),
            );
        }
        cursor += 1;
    }
    if trace && cache.len() >= MAX_GENERIC_SPECIALIZATIONS {
        eprintln!(
            "terlc native-aot: generic-specialization-budget.{}: bodies={} templates={} largest={}",
            core.module,
            cache.len(),
            cache.history.templates.len(),
            cache
                .history
                .templates
                .values()
                .max()
                .copied()
                .unwrap_or_default()
        );
    }
    if retain_generic_templates && !cache.history.parents.is_empty() {
        budget.generics.insert(core.module.clone(), cache.history);
    }
    if !retain_generic_templates {
        core.functions
            .retain(|function| !function_is_generic(function));
    }
    Ok(())
}

pub(super) type Key = (String, Vec<String>);

/// A later pass sees earlier bodies, but does not own their original call keys.
/// Keep those slots separate from keys admitted during this pass.
#[derive(Default)]
pub(super) struct Specializations {
    pub(super) entries: BTreeMap<Key, String>,
    results: HashMap<String, CoreType>,
    previous: usize,
    pub(super) reads: Option<BTreeMap<Key, String>>,
    caller: String,
    pub(super) implementation: Option<crate::terlan_typeck::CoreTraitMethodIdentity>,
    history: GenericHistory,
}

impl Specializations {
    /// Store the result beside the symbol for the entire worklist. Each
    /// caller has its own output buffer, so scanning that buffer would lose
    /// a result when a second caller reused an earlier specialization.
    pub(super) fn emit(&mut self, mut body: CoreFunction, generated: &mut Vec<CoreFunction>) {
        super::super::dynamic_return::close_specialized_return(&mut body);
        if let Some(result) = &body.core_return_type {
            self.results.insert(body.name.clone(), result.clone());
        }
        generated.push(body);
    }

    pub(super) fn result(&self, expr: &CoreExpr) -> Option<&CoreType> {
        let CoreExpr::Call { function, .. } = expr else {
            return None;
        };
        self.results.get(function)
    }

    // A hit consumes the exact name assigned by an earlier caller. A miss
    // is accounted for by the corresponding generated body and admission.
    pub(super) fn lookup(&mut self, key: &Key) -> Option<&String> {
        let name = self.entries.get(key)?;
        if let Some(reads) = &mut self.reads {
            reads.entry(key.clone()).or_insert_with(|| name.clone());
        }
        Some(name)
    }

    fn resume<'a>(history: GenericHistory, earlier: impl Iterator<Item = &'a str>) -> Self {
        // Preserve charges even if an intervening pass dropped a function.
        // Unknown pre-existing symbols are conservatively charged to every
        // template. Never infer ownership by parsing a generated symbol.
        let previous = history.parents.len()
            + earlier
                .filter(|name| !history.parents.contains_key(*name))
                .collect::<HashSet<_>>()
                .len();
        Self {
            previous,
            history,
            ..Default::default()
        }
    }

    fn chain_full(&self) -> bool {
        let mut caller = self.caller.as_str();
        for _ in 0..MAX_GENERIC_SPECIALIZATIONS {
            let Some(parent) = self.history.parents.get(caller) else {
                return false;
            };
            caller = parent;
        }
        true
    }

    pub(super) fn len(&self) -> usize {
        self.previous + self.entries.len()
    }

    pub(super) fn admit(
        &mut self,
        module: &str,
        key: Key,
        budget: &mut SpecializationBudget,
    ) -> Result<String, String> {
        // A qualified declaration owns its instantiations across lowering passes.
        // Independent methods of a single provider share only the application
        // and chain limits, so reorganizing modules cannot exhaust a local quota.
        let template = key.0.as_str();
        let unknown = self.len() - self.history.parents.len();
        let count = unknown
            + self
                .history
                .templates
                .get(template)
                .copied()
                .unwrap_or_default();
        if count >= MAX_GENERIC_SPECIALIZATIONS {
            return Err(format!(
                "{}. Template `{template}` has {count} charges",
                self.limit_error(module, &key)
            ));
        }
        if self.len() >= MAX_GENERIC_SPECIALIZATIONS && self.chain_full() {
            return Err(format!(
                "{}. Instantiation chain is full",
                self.limit_error(module, &key)
            ));
        }
        budget.reserve(SpecializationKind::Generic, module, 1)?;
        let name = format!("$aot_generic_{}_{}", key.0, self.len());
        *self
            .history
            .templates
            .entry(template.to_owned())
            .or_default() += 1;
        self.history
            .parents
            .insert(name.clone(), self.caller.clone());
        self.entries.insert(key, name.clone());
        Ok(name)
    }

    fn limit_error(&self, module: &str, requested: &Key) -> String {
        let mut counts = BTreeMap::new();
        for (template, _) in self.entries.keys() {
            *counts.entry(template.as_str()).or_insert(0usize) += 1;
        }
        let prior_keys = counts
            .get(requested.0.as_str())
            .copied()
            .unwrap_or_default();
        let mut counts: Vec<_> = counts.into_iter().collect();
        counts.sort_by_key(|&(name, count)| (std::cmp::Reverse(count), name));
        let largest = counts
            .iter()
            .take(5)
            .map(|(name, count)| format!("{name}={count}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut caller = self.caller.as_str();
        let mut chain = vec![caller];
        for _ in 0..self.history.parents.len() {
            let Some(parent) = self.history.parents.get(caller) else {
                break;
            };
            caller = parent.as_str();
            chain.push(caller);
        }
        chain.reverse();
        chain.push(&requested.0);
        // Type contracts can contain large expanded records. Bound the preview
        // without allocating a second full copy of the key on a failing path.
        let mut preview = requested.1.iter().flat_map(|ty| ty.chars().chain([' ']));
        let mut types = preview.by_ref().take(240).collect::<String>();
        if preview.next().is_some() {
            types.push('…');
        }
        format!(
            "error[native_ir.generic_budget]: module `{module}` exceeds {MAX_GENERIC_SPECIALIZATIONS} generic specializations per template or chain. \
             {} earlier bodies, {} distinct keys across {} templates. Largest counts [{}]. \
             Instantiation chain {}. Requested key [{}]. Prior keys for this template {prior_keys}",
            self.previous, self.entries.len(), counts.len(), largest, chain.join(" -> "), types.trim_end()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_budget_reports_first_caller_across_nested_instantiations() {
        let mut budget = SpecializationBudget::default();
        let mut cache = Specializations {
            // Untracked bodies count against each template. The outer and
            // inner calls can each consume their own final slot.
            previous: MAX_GENERIC_SPECIALIZATIONS - 1,
            caller: "root".into(),
            ..Default::default()
        };
        let outer = cache
            .admit(
                "sample",
                ("sample.outer".into(), vec!["Int".into()]),
                &mut budget,
            )
            .unwrap();
        cache.caller.clone_from(&outer);
        let inner = cache
            .admit(
                "sample",
                ("sample.inner".into(), vec!["Int".into()]),
                &mut budget,
            )
            .unwrap();
        cache.caller.clone_from(&inner);
        let key = ("sample.inner".into(), vec!["文".repeat(400)]);
        let error = cache.admit("sample", key.clone(), &mut budget).unwrap_err();
        assert_eq!(cache.admit("sample", key, &mut budget).unwrap_err(), error);
        assert_eq!(budget.consumed(), 2);
        assert_eq!(cache.len(), MAX_GENERIC_SPECIALIZATIONS + 1);
        assert!(error.contains("Template `sample.inner` has 128 charges"));
        assert!(error.contains("2 distinct keys across 2 templates"));
        assert!(error.contains(&format!("root -> {outer} -> {inner} -> sample.inner")));
        assert!(error.contains("sample.inner=1, sample.outer=1"));
        assert!(error.contains('…'));
        assert!(!error.contains(&"文".repeat(241)));
    }
}

#[cfg(test)]
#[path = "module/provider_test.rs"]
mod provider_test;
