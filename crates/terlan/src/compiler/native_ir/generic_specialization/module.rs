//! Per-module worklist for bounded generic function instantiation.

use super::*;
use std::time::Instant;

pub(super) fn specialize_core(
    core: &mut CoreModule,
    templates: &CallableTemplates,
    budget: &mut super::super::specialization_budget::SpecializationBudget,
    retain_generic_templates: bool,
) -> Result<(), String> {
    let previous = core
        .functions
        .iter()
        .filter(|function| function.name.starts_with("$aot_generic_"))
        .map(|function| function.name.as_str())
        .collect::<HashSet<_>>()
        .len();
    let mut cache = Specializations {
        previous,
        ..Default::default()
    };
    let trace = crate::compiler_timings::native_enabled();
    let mut cursor = 0usize;
    while cursor < core.functions.len() {
        if function_is_generic(&core.functions[cursor]) {
            cursor += 1;
            continue;
        }
        let started = Instant::now();
        cache.caller.clone_from(&core.functions[cursor].name);
        let specialization_count = cache.len();
        let mut generated = Vec::new();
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
    if !retain_generic_templates {
        core.functions
            .retain(|function| !function_is_generic(function));
    }
    Ok(())
}

type Key = (String, Vec<String>);

/// A later pass sees earlier bodies, but does not own their original call keys.
/// Keep those slots separate from keys admitted during this pass.
#[derive(Default)]
pub(super) struct Specializations {
    pub(super) entries: BTreeMap<Key, String>,
    previous: usize,
    caller: String,
    parents: BTreeMap<String, String>,
}

impl Specializations {
    fn len(&self) -> usize {
        self.previous + self.entries.len()
    }

    pub(super) fn admit(
        &mut self,
        module: &str,
        key: Key,
        budget: &mut super::super::specialization_budget::SpecializationBudget,
    ) -> Result<String, String> {
        if self.len() >= MAX_GENERIC_SPECIALIZATIONS {
            return Err(self.limit_error(module, &key));
        }
        budget.reserve(
            super::super::specialization_budget::SpecializationKind::Generic,
            module,
            1,
        )?;
        let name = format!("$aot_generic_{}_{}", key.0, self.len());
        self.parents.insert(name.clone(), self.caller.clone());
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
        for _ in 0..self.parents.len() {
            let Some(parent) = self.parents.get(caller) else {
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
            "error[native_ir.generic_budget]: module `{module}` exceeds {MAX_GENERIC_SPECIALIZATIONS} generic specializations. \
             {} earlier bodies, {} distinct keys across {} templates. Largest counts [{}]. \
             Instantiation chain {}. Requested key [{}]. Prior keys for this template {prior_keys}",
            self.previous, self.entries.len(), counts.len(), largest, chain.join(" -> "), types.trim_end()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::native_ir::specialization_budget::SpecializationBudget;

    #[test]
    fn generic_budget_reports_first_caller_across_nested_instantiations() {
        let mut budget = SpecializationBudget::default();
        let mut cache = Specializations {
            previous: MAX_GENERIC_SPECIALIZATIONS - 2,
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
        assert_eq!(cache.len(), MAX_GENERIC_SPECIALIZATIONS);
        assert!(error.contains("2 distinct keys across 2 templates"));
        assert!(error.contains(&format!("root -> {outer} -> {inner} -> sample.inner")));
        assert!(error.contains("sample.inner=1, sample.outer=1"));
        assert!(error.contains('…'));
        assert!(!error.contains(&"文".repeat(241)));
    }
}
