//! Stable declaration provenance for compiler-generated callable bodies.

use super::CoreFunction;

/// Original declaration identity, independent of specialized names and arities.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CoreFunctionSource {
    pub module: String,
    pub function: String,
    pub arity: usize,
    /// Declaration order within an overloaded name and arity, before specialization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overload: Option<usize>,
    /// Parser-owned declaration span for bodies materialized from nested declarations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_span: Option<crate::terlan_syntax::span::Span>,
}

impl CoreFunction {
    /// Returns retained provenance, or the identity of an untransformed declaration.
    pub(crate) fn source_declaration(&self, module: &str) -> CoreFunctionSource {
        self.source.clone().unwrap_or_else(|| CoreFunctionSource {
            module: module.to_string(),
            function: self.name.clone(),
            arity: self.arity,
            overload: None,
            declaration_span: None,
        })
    }
}

impl CoreFunctionSource {
    /// Keep the authored name in Core while disambiguating runtime counters and spans.
    pub(crate) fn runtime_name(&self) -> String {
        match self.overload {
            Some(index) => format!("{}$overload_{index}", self.function),
            None => self.function.clone(),
        }
    }

    /// Debug records and VM counters both key on the source callable. Assign
    /// an ordinal before pruning or specialization, while all declarations
    /// and their original spans are present. Default arity adapters retain
    /// the same identity. Byte offsets must not enter the executable cache.
    pub(crate) fn distinguish_overloads(functions: &mut [CoreFunction]) {
        let mut spans = std::collections::HashMap::<_, Vec<usize>>::new();
        for source in functions.iter().filter_map(|f| f.source.as_ref()) {
            if let Some(span) = source.declaration_span {
                let key = (source.function.as_str(), source.arity);
                spans.entry(key).or_default().push(span.start);
            }
        }
        let overloaded = spans
            .into_iter()
            .filter_map(|((name, arity), mut offsets)| {
                if offsets.len() < 2 {
                    return None;
                }
                offsets.sort_unstable();
                offsets.dedup();
                (offsets.len() > 1).then(|| ((name.to_owned(), arity), offsets))
            })
            .collect::<std::collections::HashMap<_, _>>();
        if overloaded.is_empty() {
            return;
        }
        for source in functions.iter_mut().filter_map(|f| f.source.as_mut()) {
            let Some(span) = source.declaration_span else {
                continue;
            };
            if let Some(offsets) = overloaded.get(&(source.function.clone(), source.arity)) {
                if let Ok(index) = offsets.binary_search(&span.start) {
                    source.overload = Some(index);
                }
            }
        }
    }
}
