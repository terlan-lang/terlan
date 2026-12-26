//! Secondary lookups for checked calls whose source spelling survived lowering.

use super::*;
use crate::compiler::native_ir::{
    empty_list_values, LocalFunctionIdentity, QualifiedFunctionIdentity,
};
use std::ops::{Deref, DerefMut};
use std::sync::{OnceLock, RwLock};

type Groups = BTreeMap<LocalFunctionIdentity, Vec<CoreFunction>>;

/// Build fallback indexes only when an exact lookup misses. Keep keys in
/// declaration catalog order, never a second copy of the functions.
#[derive(Default)]
pub(in crate::compiler::native_ir) struct Callables {
    groups: Groups,
    methods: OnceLock<HashMap<String, Vec<LocalFunctionIdentity>>>,
    traits: OnceLock<HashMap<String, Vec<LocalFunctionIdentity>>>,
    // Only the emptiness fact is shared. The caller still supplies its
    // checked domain and must prove every actual argument empty.
    empty_results: RwLock<HashMap<QualifiedFunctionIdentity, bool>>,
}

impl Deref for Callables {
    type Target = Groups;

    fn deref(&self) -> &Groups {
        &self.groups
    }
}

impl DerefMut for Callables {
    fn deref_mut(&mut self) -> &mut Groups {
        self.methods.take();
        self.traits.take();
        self.empty_results = RwLock::default();
        &mut self.groups
    }
}

impl Callables {
    /// Match whole qualified suffixes, including partial module paths.
    pub(in crate::compiler::native_ir::generic_specialization) fn suffix<'a, 'b>(
        &'a self,
        function: &'b str,
        arity: usize,
    ) -> impl Iterator<Item = &'a [CoreFunction]> + use<'a, 'b> {
        let methods = self.methods.get_or_init(|| {
            let mut methods = HashMap::<_, Vec<_>>::new();
            for key in self.groups.keys() {
                if let Some((_, method)) = key.0.rsplit_once('.') {
                    methods
                        .entry(method.to_owned())
                        .or_default()
                        .push(key.clone());
                }
            }
            methods
        });
        let method = function.rsplit('.').next().unwrap_or(function);
        methods
            .get(method)
            .into_iter()
            .flatten()
            .filter(move |(name, count)| {
                *count == arity
                    && name
                        .strip_suffix(function)
                        .is_some_and(|prefix| prefix.ends_with('.'))
            })
            .map(|key| self.groups[key].as_slice())
    }

    /// Generated implementation names need the checked trait identity.
    pub(in crate::compiler::native_ir::generic_specialization) fn implementations<'a>(
        &'a self,
        method: &'a str,
        arity: usize,
    ) -> impl Iterator<Item = &'a CoreFunction> + 'a {
        let traits = self.traits.get_or_init(|| {
            let mut traits = HashMap::<_, Vec<_>>::new();
            for (key, candidates) in &self.groups {
                for identity in candidates
                    .iter()
                    .filter_map(|candidate| candidate.trait_method.as_ref())
                {
                    let keys = traits.entry(identity.method.clone()).or_default();
                    if keys.last() != Some(key) {
                        keys.push(key.clone());
                    }
                }
            }
            traits
        });
        traits
            .get(method)
            .into_iter()
            .flatten()
            .filter(move |(_, count)| *count == arity)
            .flat_map(|key| &self.groups[key])
            .filter(move |candidate| {
                candidate
                    .trait_method
                    .as_ref()
                    .is_some_and(|id| id.method == method)
            })
    }
}

/// Prefer exact identities, then a unique source spelling across providers.
pub(in crate::compiler::native_ir::generic_specialization) fn callable_templates<'a>(
    templates: &'a CallableTemplates,
    module: &str,
    function: &str,
    arity: usize,
) -> Option<&'a [CoreFunction]> {
    if let Some(candidates) = templates
        .functions
        .get(&(function.to_string(), arity))
        .or_else(|| {
            templates
                .functions
                .get(&(format!("{module}.{function}"), arity))
        })
    {
        return Some(candidates.as_slice());
    }

    // Checked local function references can survive module normalization in
    // their source spelling while the callable inventory is fully qualified.
    // Accept that spelling only when it identifies one callable unambiguously.
    let mut matches = templates.functions.suffix(function, arity);
    let candidate = matches.next()?;
    matches.next().is_none().then_some(candidate)
}

impl CallableTemplates {
    /// Follow unambiguous forwarding calls, including a variadic adapter
    /// passing an empty argument pack. Stop at recursion or unknown producers.
    pub(in crate::compiler::native_ir) fn returns_empty_list<'a>(
        &'a self,
        mut producer: &'a CoreFunction,
        module: &str,
    ) -> bool {
        let mut visited = HashSet::new();
        let mut path = Vec::new();
        let proofs = &self.functions.empty_results;
        let empty = loop {
            if !visited.insert((&producer.name, producer.arity)) {
                return false;
            }
            let [clause] = producer.clauses.as_slice() else {
                return false;
            };
            let Some(body) = clause.body.core_expr.as_ref() else {
                return false;
            };
            match empty_list_values::without_list_casts(body) {
                CoreExpr::Var(name) => break producer.params.iter().any(|p| p.name == *name),
                CoreExpr::Call { function, args, .. }
                    if args.iter().all(empty_list_values::returns_empty) =>
                {
                    let owner = producer.name.rsplit_once('.').map_or(module, |(m, _)| m);
                    let key = (owner.to_owned(), function.clone(), args.len());
                    if let Ok(known) = proofs.read() {
                        if let Some(hit) = known.get(&key) {
                            break *hit;
                        }
                    }
                    let Some([next]) = callable_templates(self, owner, function, args.len()) else {
                        return false;
                    };
                    if next.name.contains('.') {
                        path.push(key);
                    } else {
                        // A local template can resolve its next call using
                        // the original caller's module. Do not share that path.
                        path.clear();
                    }
                    producer = next;
                }
                result => break empty_list_values::returns_empty(result),
            }
        };
        if !path.is_empty() {
            if let Ok(mut known) = proofs.write() {
                known.extend(path.into_iter().map(|key| (key, empty)));
            }
        }
        empty
    }
}
