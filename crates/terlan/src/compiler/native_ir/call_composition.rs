//! Admission and evaluation-context extraction for bounded suspending calls.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::terlan_syntax::span::Span;
use crate::terlan_typeck::{CoreExpr, CoreLetBinding, CorePattern, CoreType};

use super::{free_variables, may_suspend, NativeContinuation, NativeExpr, NativeType};

mod analysis;
mod contracts;
mod region;
mod tail_entries;
use tail_entries::TailEntries;

pub(super) use analysis::*;
#[cfg(test)]
pub(super) use contracts::validate_call_then_contracts;
pub(super) use contracts::{
    close_call_contracts, refresh_recursive_call_contracts,
    validate_call_then_contracts_with_destinations, CallContracts,
};
pub(super) use region::{composed_call_region, direct_call_region};

// Large generated services and typed repository tools can legitimately compose
// several thousand suspension sites. Keep a finite compiler resource budget
// against pathological graphs while admitting the measured self-validation
// workload with greater than two-times headroom.
pub(super) const MAX_COMPOSED_CALL_CONTINUATIONS: usize = 16_384;

pub(super) fn suspending_call_count(
    expr: &CoreExpr,
    suspending: &HashSet<(String, usize)>,
) -> usize {
    let mut count = 0;
    super::application_calls::any_evaluated(expr, &mut |node| {
        count += usize::from(super::application_calls::suspending_call(node, suspending));
        false
    });
    count
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct ComposedCallProfile {
    pub(super) continuations: Arc<Vec<ComposedContinuationProfile>>,
    pub(super) entries: Arc<Vec<u64>>,
    pub(super) tail_entries: Arc<TailEntries>,
}

/// The bounded ABI metadata needed to call a shared continuation body.
#[derive(Clone, Eq, PartialEq, serde::Serialize)]
pub(super) struct ComposedContinuationProfile {
    pub(super) id: u64,
    pub(super) source_span: Option<Span>,
    pub(super) params: Vec<NativeType>,
    pub(super) body: NativeExpr,
    pub(super) completion_result: bool,
}

pub(super) struct RecursiveReductionMember {
    pub(super) module: String,
    pub(super) function_name: String,
    pub(super) arity: usize,
    pub(super) function: usize,
    pub(super) params: Vec<NativeType>,
}

#[derive(Clone, Debug)]
pub(super) struct CallRegion {
    pub(super) prefix: Vec<CoreLetBinding>,
    pub(super) target: CallTarget,
    pub(super) args: Vec<CoreExpr>,
    pub(super) resume: CoreExpr,
    pub(super) result_name: String,
    pub(super) gates: Vec<CallGate>,
    pub(super) join: Option<CallJoin>,
}

#[derive(Clone, Debug)]
pub(super) enum CallTarget {
    Direct(String),
    Dynamic(Box<CoreExpr>),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct DynamicCallSignature {
    pub(super) parameters: Vec<NativeType>,
    pub(super) result: NativeType,
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct DynamicTargetProfile {
    pub(super) export_id: u64,
    pub(super) source: String,
    pub(super) profile: ComposedCallProfile,
}

pub(super) type DynamicCallProfiles = HashMap<DynamicCallSignature, Vec<DynamicTargetProfile>>;

#[derive(Clone, Debug)]
pub(super) struct CallJoin {
    pub(super) result_name: String,
    pub(super) resume: CoreExpr,
}

/// One short-circuit decision that must be evaluated before entering a call.
#[derive(Clone, Debug)]
pub(super) struct CallGate {
    pub(super) condition: CoreExpr,
    pub(super) call_when_true: bool,
    pub(super) prefix: Vec<CoreLetBinding>,
    pub(super) bypass_resume: CoreExpr,
}

fn unconditional_true_prefix(
    expr: &CoreExpr,
    suspending: &HashSet<(String, usize)>,
) -> Option<Vec<CoreLetBinding>> {
    match expr {
        CoreExpr::Atom(value) | CoreExpr::Var(value) if value == "true" => Some(Vec::new()),
        CoreExpr::Let { bindings, body }
            if bindings.iter().all(|binding| {
                matches!(binding.pattern, CorePattern::Var(_))
                    && !may_suspend(&binding.value, suspending)
            }) =>
        {
            let mut prefix = bindings.clone();
            prefix.extend(unconditional_true_prefix(body, suspending)?);
            Some(prefix)
        }
        _ => None,
    }
}

pub(super) fn is_composable_suspending_body(
    body: &CoreExpr,
    suspending: &HashSet<(String, usize)>,
    composable: &HashSet<(String, usize)>,
) -> bool {
    let summary = composition(body, suspending, composable);
    summary.closed && (1..=MAX_COMPOSED_CALL_CONTINUATIONS).contains(&summary.continuations)
}

struct Composition {
    continuations: usize,
    closed: bool,
}

/// Count transitions and check each direct target in one pass. An indirect
/// call contributes a continuation. Its targets are validated from profiles.
fn composition(
    body: &CoreExpr,
    suspending: &HashSet<(String, usize)>,
    composable: &HashSet<(String, usize)>,
) -> Composition {
    let mut closed = true;
    let mut direct = 0;
    let transitions = super::application_calls::walk_immediate_calls(body, &mut |name, args| {
        if !suspending.is_empty() {
            let identity = (name.to_owned(), args.len());
            if suspending.contains(&identity) {
                direct += 1;
                closed &= composable.contains(&identity);
            }
        }
    });
    Composition {
        continuations: direct + transitions,
        closed,
    }
}

pub(super) fn composable_suspension_gap_reason(
    body: &CoreExpr,
    suspending: &HashSet<(String, usize)>,
    composable: &HashSet<(String, usize)>,
) -> String {
    let Composition {
        continuations: continuation_count,
        closed,
    } = composition(body, suspending, composable);
    if continuation_count == 0 {
        return "suspension reachability and continuation counting disagree: no continuation-producing expression was counted".to_string();
    }
    if continuation_count > MAX_COMPOSED_CALL_CONTINUATIONS {
        return format!(
            "candidate requires {continuation_count} continuation records; maximum is {MAX_COMPOSED_CALL_CONTINUATIONS}"
        );
    }
    if !closed {
        return "candidate reaches a suspension target outside the closed composable set"
            .to_string();
    }
    "candidate failed composable suspension admission without a reported invariant violation"
        .to_string()
}

impl ComposedCallProfile {
    pub(super) fn pure() -> Self {
        Self {
            continuations: Arc::new(Vec::new()),
            entries: Arc::new(Vec::new()),
            tail_entries: Arc::default(),
        }
    }

    /// Describes the cyclic resume graph of one direct self-recursive
    /// reduction loop.
    ///
    /// The VM may enter the reduction continuation repeatedly before the
    /// function completes. `CallThen` keeps the outer caller's captures on
    /// every parked edge and routes synchronous completion through a distinct
    /// result node.
    pub(super) fn recursive_component(
        entry_module: &str,
        entry_function: &str,
        entry_arity: usize,
        result: NativeType,
        members: Vec<RecursiveReductionMember>,
    ) -> Self {
        let completion_id = super::identity::stable_reduction_completion_id(
            entry_module,
            entry_function,
            entry_arity,
        );
        let reductions = members
            .iter()
            .map(|member| {
                (
                    super::identity::stable_reduction_continuation_id(
                        &member.module,
                        &member.function_name,
                        member.arity,
                    ),
                    member,
                )
            })
            .collect::<Vec<_>>();
        let resumes = reductions
            .iter()
            .map(|(id, member)| super::NativeCallResume {
                callee_continuation_id: *id,
                callee_capture_count: member.params.len(),
                continuation_id: *id,
                caller_value_start: 0,
            })
            .collect::<Vec<_>>();
        let mut continuations = reductions
            .iter()
            .map(|(id, member)| ComposedContinuationProfile {
                id: *id,
                source_span: None,
                params: member.params.clone(),
                body: NativeExpr::CallThen {
                    failure: None,
                    function: member.function,
                    args: (0..member.params.len()).map(NativeExpr::Param).collect(),
                    resumes: resumes.clone(),
                    completion_continuation_id: completion_id,
                    completion_function: None,
                    values: Vec::new(),
                },
                completion_result: false,
            })
            .collect::<Vec<_>>();
        let completion = ComposedContinuationProfile {
            id: completion_id,
            source_span: None,
            params: vec![result],
            body: NativeExpr::Param(0),
            completion_result: true,
        };
        continuations.push(completion);
        Self {
            entries: Arc::new(reductions.iter().map(|(id, _)| *id).collect()),
            continuations: Arc::new(continuations),
            tail_entries: Arc::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn new(
        function_body: &NativeExpr,
        continuations: &[NativeContinuation],
        terminal_profiles: &HashMap<usize, ComposedCallProfile>,
    ) -> Option<Self> {
        ContinuationAnalysis::single(continuations, terminal_profiles, &HashMap::new())
            .build(function_body)
            .ok()
    }
}

/// A function and its lifted closures share an immutable continuation pool
/// and the same view of external profiles during one convergence attempt.
/// Only direct edges are reusable. Tail resolution and reachability belong
/// to each root, including roots that fail validation.
pub(super) struct ContinuationAnalysis<'a> {
    continuations: &'a [NativeContinuation],
    pub(super) terminal: &'a HashMap<usize, ComposedCallProfile>,
    pub(super) dynamic: &'a DynamicCallProfiles,
    signatures: Option<Vec<DynamicCallSignature>>,
    shared_edges: Option<OnceCell<Vec<ProfileEdges>>>,
    available: OnceCell<HashMap<u64, &'a ComposedContinuationProfile>>,
}

impl<'a> ContinuationAnalysis<'a> {
    pub(super) fn single(
        continuations: &'a [NativeContinuation],
        terminal: &'a HashMap<usize, ComposedCallProfile>,
        dynamic: &'a DynamicCallProfiles,
    ) -> Self {
        Self {
            continuations,
            terminal,
            dynamic,
            signatures: None,
            shared_edges: None,
            available: OnceCell::new(),
        }
    }

    pub(super) fn track_dependencies(mut self, has_lifted_functions: bool) -> Self {
        self.signatures = Some(Vec::new());
        self.shared_edges = has_lifted_functions.then(OnceCell::new);
        self
    }

    pub(super) fn into_signatures(self) -> Vec<DynamicCallSignature> {
        self.signatures.unwrap_or_default()
    }

    fn available_by_id(&self) -> &HashMap<u64, &'a ComposedContinuationProfile> {
        self.available.get_or_init(|| {
            self.terminal
                .values()
                .flat_map(|profile| profile.continuations.iter())
                .chain(
                    self.dynamic
                        .values()
                        .flatten()
                        .flat_map(|target| target.profile.continuations.iter()),
                )
                .map(|continuation| (continuation.id, continuation))
                .collect()
        })
    }

    /// Keep the exact failed graph invariant for fixed-point diagnostics.
    pub(super) fn build(
        &mut self,
        function_body: &NativeExpr,
    ) -> super::NativeIrResult<ComposedCallProfile> {
        let mut signatures = self.signatures.as_mut();
        let mut root = ProfileEdges::scan(function_body, signatures.as_deref_mut());
        let shared = self.shared_edges.as_ref().map(|cache| {
            cache.get_or_init(|| {
                self.continuations
                    .iter()
                    .map(|item| ProfileEdges::scan(&item.body, signatures.as_deref_mut()))
                    .collect()
            })
        });
        let mut continuation_pool = self
            .continuations
            .iter()
            .enumerate()
            .map(|(index, continuation)| ProfileNode {
                id: continuation.id,
                source_span: continuation.source_span,
                params: &continuation.params,
                body: &continuation.body,
                edges: match shared {
                    Some(edges) => Cow::Borrowed(&edges[index]),
                    None => Cow::Owned(ProfileEdges::scan(
                        &continuation.body,
                        signatures.as_deref_mut(),
                    )),
                },
            })
            .collect::<Vec<_>>();
        let mut positions = continuation_pool
            .iter()
            .enumerate()
            .map(|(index, node)| (node.id, index))
            .collect::<HashMap<_, _>>();
        let targets = root
            .tails
            .iter()
            .chain(continuation_pool.iter().flat_map(|node| &node.edges.tails))
            .copied()
            .collect::<Vec<_>>();
        let tail_entries = TailEntries::resolve(targets, self.terminal, |entry| {
            // A tail callee owns the executable body. Keep only its outward
            // identities and capture shapes in the caller.
            if let std::collections::hash_map::Entry::Vacant(position) = positions.entry(entry.id) {
                position.insert(continuation_pool.len());
                continuation_pool.push(ProfileNode::opaque(entry));
            }
        })?;
        // `CallThen` also exposes callee-owned continuation identities.  Add
        // shape-only records so fixed-point admission can validate those
        // edges without materializing another copy of their bodies.
        let mut outward_ids = root.outward.clone();
        outward_ids.extend(
            continuation_pool
                .iter()
                .flat_map(|node| node.edges.outward.iter().copied()),
        );
        outward_ids.sort_unstable();
        outward_ids.dedup();
        let missing_ids = outward_ids
            .into_iter()
            .filter(|id| !positions.contains_key(id))
            .collect::<Vec<_>>();
        for id in missing_ids {
            let source = self.available_by_id().get(&id).copied().ok_or_else(|| {
                format!("outward continuation {id} has no available suspension profile")
            })?;
            positions.insert(id, continuation_pool.len());
            continuation_pool.push(ProfileNode::opaque(source));
        }
        if continuation_pool.is_empty() || continuation_pool.len() > MAX_COMPOSED_CALL_CONTINUATIONS
        {
            return Err(format!(
                "profile continuation width {} is outside 1..={MAX_COMPOSED_CALL_CONTINUATIONS}",
                continuation_pool.len()
            )
            .into());
        }

        if positions.len() != continuation_pool.len() {
            return Err("profile contains duplicate continuation identities".into());
        }
        let mut completion_ids = HashSet::new();
        let mut yield_ids = HashSet::new();
        root.resolve_tails(&tail_entries);
        for node in &mut continuation_pool {
            if !node.edges.tails.is_empty() {
                node.edges.to_mut().resolve_tails(&tail_entries);
            }
        }
        for edges in
            std::iter::once(&root).chain(continuation_pool.iter().map(|node| node.edges.as_ref()))
        {
            completion_ids.extend(edges.completions.iter().copied());
            yield_ids.extend(edges.outward.iter().copied());
        }
        if completion_ids.iter().any(|id| yield_ids.contains(id)) {
            let mut overlap = completion_ids
                .intersection(&yield_ids)
                .copied()
                .collect::<Vec<_>>();
            overlap.sort_unstable();
            let sites = overlap
                .iter()
                .map(|id| {
                    let mut completion_sites = Vec::new();
                    let mut yield_sites = Vec::new();
                    if root.completions.contains(id) {
                        completion_sites.push("function".to_string());
                    }
                    if root.outward.contains(id) {
                        yield_sites.push("function".to_string());
                    }
                    for continuation in &continuation_pool {
                        if continuation.edges.completions.contains(id) {
                            completion_sites.push(format!("continuation {}", continuation.id));
                        }
                        if continuation.edges.outward.contains(id) {
                            yield_sites.push(format!("continuation {}", continuation.id));
                        }
                    }
                    format!("{id}: completion={completion_sites:?}, outward={yield_sites:?}")
                })
                .collect::<Vec<_>>();
            return Err(format!(
                "continuations {overlap:?} are both completion and outward-yield entries ({})",
                sites.join("; ")
            )
            .into());
        }
        // A synchronous call can enter a completion that performs the first
        // suspension. Start from all control edges, not just immediate yields.
        let initial_entries = root.successors();
        if initial_entries.is_empty() {
            return Err("function body exposes no initial suspension entry".into());
        }
        let mut next_ids = initial_entries;

        let mut ordered = Vec::with_capacity(continuation_pool.len());
        let mut visited = HashSet::with_capacity(continuation_pool.len());
        while let Some(id) = next_ids.pop() {
            if !visited.insert(id) {
                continue;
            }
            let continuation = positions
                .get(&id)
                .map(|&index| &continuation_pool[index])
                .ok_or_else(|| {
                    format!("reachable suspension edge references absent continuation {id}")
                })?;
            ordered.push(continuation.to_profile(&completion_ids));
            next_ids.extend(continuation.edges.successors());
        }
        // Structured control lowering can retain branch-local continuation
        // records after a condition was folded or a shared entry was
        // interned. They are not reachable from this function's primary
        // entry, but may still be referenced by the lowered module until
        // application-wide continuation materialization. Preserve those
        // records in the profile without advertising them as call entries.
        for continuation in &continuation_pool {
            if visited.insert(continuation.id) {
                ordered.push(continuation.to_profile(&completion_ids));
            }
        }
        // A composed call can complete several inner calls synchronously
        // before its first externally visible yield. After the caller resumes
        // that yield, later stages can likewise expose any other reachable
        // yield in the continuation graph. Advertise the complete reachable
        // outward-yield set so every generated call contract accepts every
        // continuation identity that the callee can legitimately return.
        let mut entries = ordered
            .iter()
            .filter(|continuation| yield_ids.contains(&continuation.id))
            .map(|continuation| continuation.id)
            .collect::<Vec<_>>();
        entries.sort_unstable();
        entries.dedup();
        Ok(ComposedCallProfile {
            continuations: Arc::new(ordered),
            entries: Arc::new(entries),
            tail_entries: Arc::new(tail_entries),
        })
    }
}

/// Borrow checked bodies until graph validation succeeds. A callee-owned
/// entry contributes its shape but never a copy of the callee's body.
struct ProfileNode<'a> {
    id: u64,
    source_span: Option<Span>,
    params: &'a [NativeType],
    body: &'a NativeExpr,
    edges: Cow<'a, ProfileEdges>,
}

impl<'a> ProfileNode<'a> {
    fn opaque(entry: &'a ComposedContinuationProfile) -> Self {
        Self {
            id: entry.id,
            source_span: entry.source_span,
            params: &entry.params,
            body: &NativeExpr::Unit,
            edges: Cow::Owned(ProfileEdges::default()),
        }
    }

    fn to_profile(&self, completions: &HashSet<u64>) -> ComposedContinuationProfile {
        ComposedContinuationProfile {
            id: self.id,
            source_span: self.source_span,
            params: self.params.to_vec(),
            body: self.body.clone(),
            completion_result: completions.contains(&self.id),
        }
    }
}

mod profile_diagnostics;
pub(super) use profile_diagnostics::profile_gap_reason;
