//! Reuse generic rewrites, direct functions and suspension lowering inputs.
//! Profile convergence, recursive components and closure lifting remain under
//! the application lowerer's control. No finalization pass is skipped here.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use super::super::reuse_encoding::digest;
mod suspension;
pub(super) use suspension::{dynamic_digest, ProfileDigests, SuspensionCache};

use super::super::{
    constructors::{ApplicationLayouts, LayoutMap},
    stable_export_id, NativeFunction,
};
use super::*;

/// Kept in the same verified snapshot as the native bodies. A failed build
/// must not replace either phase of a previously successful compilation.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoweringProofs {
    native: BTreeMap<u64, String>,
    generic: BTreeMap<String, String>,
    suspension: BTreeMap<String, String>,
}

/// A prior native body is eligible only if it is byte-for-byte the one seen
/// *before* finalization. Tail rewriting or continuation materialization can
/// change a function after that point, in which case its proof won't match.
#[derive(Default)]
pub(crate) struct FunctionReuse {
    prior: HashMap<u64, (String, NativeFunction)>,
    current: Mutex<BTreeMap<u64, String>>,
    hits: AtomicUsize,
    // Pre-assembly work on selected candidates, excluding generated helpers.
    pub(super) work: std::sync::OnceLock<(usize, usize, usize)>,
    pub(super) suspension: Mutex<SuspensionCache>,
    pub(in crate::compiler::native_ir) generic:
        Mutex<super::super::generic_specialization::RewriteCache>,
}

impl FunctionReuse {
    pub(crate) fn from_prior(mut proofs: LoweringProofs, modules: Vec<NativeModule>) -> Self {
        let prior = modules
            .into_iter()
            .flat_map(|module| module.functions)
            .filter_map(|function| {
                let id = function.export_id;
                proofs
                    .native
                    .remove(&id)
                    .map(|proof| (id, (proof, function)))
            })
            .collect();
        Self {
            prior,
            suspension: Mutex::new(SuspensionCache::new(proofs.suspension)),
            generic: Mutex::new(super::super::generic_specialization::RewriteCache::new(
                proofs.generic,
            )),
            ..Self::default()
        }
    }

    pub(crate) fn finish(self) -> LoweringProofs {
        LoweringProofs {
            native: self.current.into_inner().unwrap_or_default(),
            suspension: self.suspension.into_inner().unwrap_or_default().finish(),
            generic: self.generic.into_inner().unwrap_or_default().finish(),
        }
    }

    /// Selected candidates, distinct candidates lowered and total attempts.
    pub(crate) fn lowering_work(&self) -> (usize, usize, usize) {
        self.work.get().copied().unwrap_or_default()
    }

    pub(crate) fn hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed) + self.suspension.lock().map_or(0, |cache| cache.hits())
    }
}

/// The candidate and its environment are immutable from admission through
/// emission. Dynamic callees and suspension dependencies may still change.
pub(super) struct CandidateInput<'a> {
    reuse: &'a FunctionReuse,
    environment: &'a str,
    candidate: Candidate<'a>,
    scope: ReuseScope,
    base: std::sync::OnceLock<Option<String>>,
}

impl<'a> CandidateInput<'a> {
    /// Bind each proof to its immutable inputs once in native index order.
    pub(super) fn bind_selected(
        reuse: &'a FunctionReuse,
        keys: &'a HashMap<&str, String>,
        candidates: &[Candidate<'a>],
        selected: &[bool],
        scopes: Vec<ReuseScope>,
    ) -> Option<Vec<Self>> {
        candidates
            .iter()
            .zip(selected)
            .zip(scopes)
            .filter(|((_, active), _)| **active)
            .map(|((&candidate, _), scope)| {
                Some(Self {
                    reuse,
                    environment: keys.get(candidate.core.module.as_str())?,
                    candidate,
                    scope,
                    base: std::sync::OnceLock::new(),
                })
            })
            .collect()
    }

    /// Direct emission stores no lifted bodies or callback identities.
    pub(super) fn direct_branch(&self) -> Option<Branch<'a>> {
        if self.scope != ReuseScope::Direct {
            return None;
        }
        self.branch(None)
    }

    /// Suspension entries retain lifted functions. A factory without an
    /// invocation depends only on its body, environment and named callees.
    pub(super) fn profile_branch(
        &self,
        dynamic: impl FnOnce() -> Option<String>,
    ) -> Option<Branch<'a>> {
        let targets = match self.scope {
            ReuseScope::Blocked => return None,
            ReuseScope::Direct | ReuseScope::DefinesCallable => None,
            ReuseScope::Dynamic => Some(dynamic()?),
        };
        self.branch(targets)
    }

    fn branch(&self, targets: Option<String>) -> Option<Branch<'a>> {
        let candidate = self.candidate;
        let function = candidate.function;
        let base = self
            .base
            .get_or_init(|| digest(&(self.environment, &candidate.core.module, function)))
            .as_ref()?;
        let input = match targets {
            Some(targets) => digest(&(base, targets))?,
            None => base.clone(),
        };
        Some(Branch {
            reuse: self.reuse,
            id: stable_export_id(&candidate.core.module, &function.name, function.arity),
            input,
        })
    }
}

pub(super) struct Branch<'a> {
    reuse: &'a FunctionReuse,
    id: u64,
    input: String,
}

impl Branch<'_> {
    pub(super) fn restore(&self) -> Option<NativeFunction> {
        let (expected, function) = self.reuse.prior.get(&self.id)?;
        if digest(&(&self.input, function))? != *expected {
            return None;
        }
        self.reuse
            .current
            .lock()
            .ok()?
            .insert(self.id, expected.clone());
        self.reuse.hits.fetch_add(1, Ordering::Relaxed);
        Some(function.clone())
    }

    pub(super) fn record(&self, function: &NativeFunction) {
        if let Some(proof) = digest(&(&self.input, function)) {
            if let Ok(mut current) = self.reuse.current.lock() {
                current.insert(self.id, proof);
            }
        }
    }
}

/// Hash each live shared value once. Addresses only identify work inside
/// this call, never a persisted input. The owners outlive every worker.
fn shared_digests<'a, T: Sync + 'a>(
    values: impl Iterator<Item = &'a Arc<T>>,
    hash: impl Fn(&T) -> Option<String> + Sync,
) -> Option<HashMap<usize, String>> {
    let unique: HashMap<_, _> = values
        .map(|value| (Arc::as_ptr(value) as usize, value.as_ref()))
        .collect();
    let mut rows = unique
        .into_iter()
        .map(|(id, value)| (id, value, None))
        .collect::<Vec<_>>();
    crate::compiler_workers::for_each_mut(
        "environment-inputs",
        &mut rows,
        16,
        |(_, value, key)| {
            *key = hash(value);
            Ok(())
        },
    )
    .ok()?;
    rows.into_iter()
        .map(|(id, _, key)| Some((id, key?)))
        .collect()
}

/// Cover actual lowering inputs, including aliases, physical layouts and
/// inferred dynamic return types. Pointers only deduplicate work during this
/// invocation. The persisted key contains values and stable names exclusively.
/// An index reassignment invalidates reuse until the target can be rebound.
pub(super) fn environment_keys<'a>(
    environments: &HashMap<&'a str, ModuleLoweringEnvironment>,
    layouts: &ApplicationLayouts,
    labels: &HashMap<usize, String>,
    suspending_native: &HashSet<usize>,
) -> Option<HashMap<&'a str, String>> {
    let type_keys = shared_digests(
        environments
            .values()
            .flat_map(|environment| environment.2.values()),
        digest,
    )?;
    // Every module depends on the qualified declarations. Hash that table
    // once, then combine its digest with the module's private bindings.
    let tables = environments
        .keys()
        .map(|module| layouts.get(*module))
        .collect::<Option<Vec<_>>>()?;
    let shared = tables
        .iter()
        .filter_map(|table| table.shared())
        .map(|map| (std::ptr::from_ref(map), map))
        .collect::<HashMap<_, _>>();
    let layout_keys = shared_digests(
        shared
            .values()
            .flat_map(|map| map.values())
            .chain(tables.iter().flat_map(|table| table.local().values())),
        |layout| {
            digest(&(
                &layout.parameters,
                &layout.parameter_core_types,
                layout.result,
                &layout.result_core_type,
                &layout.encoded_layout,
            ))
        },
    )?;
    let fingerprint = |map: &LayoutMap| {
        let mut entries = BTreeMap::new();
        for (name, layout) in map {
            entries.insert(name, layout_keys.get(&(Arc::as_ptr(layout) as usize))?);
        }
        digest(&entries.into_iter().collect::<Vec<_>>())
    };
    let shared_keys = shared
        .into_iter()
        .map(|(address, map)| Some((address as usize, fingerprint(map)?)))
        .collect::<Option<HashMap<_, _>>>()?;
    let compute = |module: &str| {
        let (names, types, core_types, shapes, suspending) = environments.get(module)?;
        let mut functions = BTreeMap::new();
        for (name, index) in names {
            let core = match core_types.get(name) {
                Some(ty) => Some(type_keys.get(&(Arc::as_ptr(ty) as usize))?),
                None => None,
            };
            let shape = shapes
                .get(name)
                .map(|shape| (shape.id, &shape.parameters, shape.result));
            functions.insert(
                name,
                (
                    index,
                    labels.get(index)?,
                    types.get(name),
                    core,
                    shape,
                    suspending.contains(name),
                    suspending_native.contains(index),
                ),
            );
        }
        let table = layouts.get(module)?;
        let base = match table.shared() {
            Some(map) => Some(shared_keys.get(&(std::ptr::from_ref(map) as usize))?),
            None => None,
        };
        digest(&(
            functions.into_iter().collect::<Vec<_>>(),
            base,
            fingerprint(table.local())?,
        ))
    };
    let mut rows = environments
        .keys()
        .map(|&module| (module, None))
        .collect::<Vec<_>>();
    crate::compiler_workers::for_each_mut("environment-keys", &mut rows, 16, |(module, key)| {
        *key = compute(module);
        Ok(())
    })
    .ok()?;
    rows.into_iter()
        .map(|(module, key)| Some((module, key?)))
        .collect()
}

#[test]
fn shared_layout_changes_rekey_consumers_but_local_records_stay_private() {
    use super::super::{
        constructors::native_application_constructor_layouts,
        source_constructor_test::checked_source_cores,
    };
    use crate::terlan_typeck::CoreMapTypeField;

    let mut cores = checked_source_cores(&[
        "module layout.Owner. pub struct Item { count: Int }. pub check(): Int -> 1.",
        "module layout.Other. pub check(): Int -> 2.",
    ]);
    super::super::nominal_identity::qualify_application_nominal_types(&mut cores);
    let environments = HashMap::from([
        ("layout.Owner", ModuleLoweringEnvironment::default()),
        ("layout.Other", ModuleLoweringEnvironment::default()),
    ]);
    let keys = |cores: &mut [CoreModule]| {
        let tables = native_application_constructor_layouts(cores).unwrap();
        let owner = &tables["layout.Owner"];
        let other = &tables["layout.Other"];
        assert!(std::ptr::eq(
            owner.shared().unwrap(),
            other.shared().unwrap()
        ));
        assert!(owner.local().contains_key(&("Item".into(), 1)));
        assert!(!other.contains_key(&("Item".into(), 1)));
        environment_keys(&environments, &tables, &HashMap::new(), &HashSet::new()).unwrap()
    };
    let original = keys(&mut cores);
    assert_eq!(original, keys(&mut cores));
    cores[1].functions[0].clauses[0].body.core_expr = Some(CoreExpr::Cast {
        expr: Box::new(CoreExpr::Var("input".into())),
        target_type: CoreType::Map(vec![CoreMapTypeField {
            key: "count".into(),
            operator: ":".into(),
            readonly: false,
            value: CoreType::Int,
        }]),
    });
    let local = keys(&mut cores);
    assert_eq!(original["layout.Owner"], local["layout.Owner"]);
    assert_ne!(original["layout.Other"], local["layout.Other"]);
    let CoreType::Struct { fields, .. } = cores[0].types[0].core_body.as_mut().unwrap() else {
        panic!("Item must be a struct");
    };
    Arc::make_mut(fields)[0].ty = CoreType::Bool;
    let changed = keys(&mut cores);
    for module in environments.keys() {
        assert_ne!(local[module], changed[module]);
    }
}
