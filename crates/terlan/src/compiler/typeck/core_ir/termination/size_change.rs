//! Callee-first termination proofs and lexicographic size-change classification.

use super::*;
use crate::terlan_typeck::call_graph::strongly_connected_components;
use std::collections::BTreeSet;

/// Prove each recursive component once, requiring totality of all callees
/// outside the component even when a particular input avoids the call.
pub(super) fn analyze_components(
    functions: &[CoreFunction],
    facts: &[FunctionFacts],
) -> Vec<CoreFunctionTerminationEvidence> {
    let graph = facts
        .iter()
        .map(|fact| fact.calls.iter().map(|(target, _)| *target).collect())
        .collect::<Vec<_>>();
    let ids = strongly_connected_components(&graph);
    let mut groups = vec![Vec::new(); ids.iter().max().map_or(0, |id| id + 1)];
    for (index, &id) in ids.iter().enumerate() {
        groups[id].push(index);
    }
    let mut states = vec![CoreTerminationState::Unproven; groups.len()];
    let mut evidence = Vec::with_capacity(functions.len());
    for (id, members) in groups.iter().enumerate().rev() {
        let mut recursive_calls = Vec::new();
        let mut callees_proven = true;
        for &index in members {
            callees_proven &= !facts[index].unresolved_call;
            for (target, edge) in &facts[index].calls {
                if ids[*target] == id {
                    recursive_calls.push(edge.clone());
                } else {
                    callees_proven &= states[ids[*target]] == CoreTerminationState::Proven;
                }
            }
        }
        recursive_calls.sort_by(edge_order);
        let recursive = !recursive_calls.is_empty();
        let actor_cycle = recursive && members.iter().any(|&i| facts[i].actor_operations);
        let (state, reason, measure) = classify_component(
            recursive,
            actor_cycle,
            members.len(),
            functions[members[0]].arity,
            &recursive_calls,
        );
        let unconditional = !actor_cycle
            && members.iter().all(|&index| {
                forwards_unchanged(&functions[index], &facts[index]).is_some_and(|target| {
                    ids[target] == id
                        || states[ids[target]] == CoreTerminationState::ProvenNonterminating
                })
            });
        let (state, reason, measure) = if unconditional {
            (
                CoreTerminationState::ProvenNonterminating,
                if recursive {
                    CoreTerminationReason::UnconditionalCycle
                } else {
                    CoreTerminationReason::NonterminatingCallee
                },
                Vec::new(),
            )
        } else if state == CoreTerminationState::Proven && !callees_proven {
            (
                CoreTerminationState::Unproven,
                CoreTerminationReason::UnprovenCallee,
                Vec::new(),
            )
        } else {
            (state, reason, measure)
        };
        states[id] = state;
        let component = if recursive {
            members
                .iter()
                .map(|&i| format!("{}/{}", functions[i].name, functions[i].arity))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        for &index in members {
            let function = &functions[index];
            evidence.push(CoreFunctionTerminationEvidence {
                function: function.name.clone(),
                arity: function.arity,
                state,
                reason,
                actor_behavior: if actor_cycle {
                    CoreActorBehavior::Persistent
                } else if facts[index].actor_operations {
                    CoreActorBehavior::FiniteWorker
                } else {
                    CoreActorBehavior::NotActor
                },
                component: component.clone(),
                measure: measure.clone(),
                recursive_calls: recursive_calls.clone(),
            });
        }
    }
    evidence
}

/// A sole, unguarded forwarding clause must reach its resolved target.
/// Reuse the checked edge for identity and parameter origins. Conditionals,
/// argument computations, patterns that can fail and indirect calls cannot
/// establish divergence, even when their only recorded call is recursive.
fn forwards_unchanged(function: &CoreFunction, facts: &FunctionFacts) -> Option<usize> {
    use super::super::CorePattern;
    let [clause] = function.clauses.as_slice() else {
        return None;
    };
    let [(target, edge)] = facts.calls.as_slice() else {
        return None;
    };
    if facts.unresolved_call
        || clause.guard.is_some()
        || clause.core_patterns.len() != function.arity
        || !clause
            .core_patterns
            .iter()
            .all(|pattern| matches!(pattern, Some(CorePattern::Var(_))))
        || !matches!(
            clause.body.core_expr,
            Some(CoreExpr::Call { .. } | CoreExpr::RemoteCall { .. })
        )
        || edge.callee_arity != function.arity
        || !edge
            .argument_relations
            .iter()
            .all(|r| *r == CoreDecreaseKind::NonIncreasing)
    {
        return None;
    }
    Some(*target)
}

/// Classifies a recursive component from its witnessed decrease and yield edges.
fn classify_component(
    recursive: bool,
    actor_cycle: bool,
    component_len: usize,
    arity: usize,
    edges: &[CoreRecursiveCallEvidence],
) -> (CoreTerminationState, CoreTerminationReason, Vec<usize>) {
    if !recursive {
        return (
            CoreTerminationState::Proven,
            CoreTerminationReason::NonRecursive,
            Vec::new(),
        );
    }
    if actor_cycle {
        if !edges.is_empty()
            && edges
                .iter()
                .all(|edge| !edge.productivity_boundaries.is_empty())
        {
            return (
                CoreTerminationState::ProductivePersistent,
                CoreTerminationReason::ActorCycleProductive,
                Vec::new(),
            );
        }
        return (
            CoreTerminationState::IntentionalPersistent,
            CoreTerminationReason::ActorCycleMissingProductivityBoundary,
            Vec::new(),
        );
    }
    let Some(measure) = find_lexicographic_measure(arity, edges) else {
        let reason = if edges
            .iter()
            .any(|edge| edge.argument_relations.iter().any(|item| item.is_strict()))
        {
            CoreTerminationReason::RecursiveEdgeNotDecreasing
        } else {
            CoreTerminationReason::UnsupportedRecursiveShape
        };
        return (CoreTerminationState::Unproven, reason, Vec::new());
    };
    let strict_kinds = edges
        .iter()
        .flat_map(|edge| edge.argument_relations.iter().copied())
        .filter(|relation| relation.is_strict())
        .collect::<BTreeSet<_>>();
    let reason = if component_len > 1 {
        CoreTerminationReason::MutualSizeChange
    } else if measure.len() > 1 {
        CoreTerminationReason::LexicographicDescent
    } else if strict_kinds == BTreeSet::from([CoreDecreaseKind::Structural]) {
        CoreTerminationReason::StructuralDescent
    } else {
        CoreTerminationReason::GuardedIntegerDescent
    };
    (CoreTerminationState::Proven, reason, measure)
}

fn find_lexicographic_measure(
    arity: usize,
    edges: &[CoreRecursiveCallEvidence],
) -> Option<Vec<usize>> {
    if edges.is_empty()
        || edges
            .iter()
            .any(|edge| edge.argument_relations.len() != arity)
    {
        return None;
    }
    // Prefer a single witness. For a longer order, a position is safe
    // first whenever no remaining edge increases there. It discharges
    // every strict edge and cannot invalidate any order on the others.
    // Each step removes at least one edge, so no permutations are needed.
    for index in 0..arity {
        if edges
            .iter()
            .all(|edge| edge.argument_relations[index].is_strict())
        {
            return Some(vec![index]);
        }
    }
    let mut remaining = edges.iter().collect::<Vec<_>>();
    let mut measure = Vec::new();
    while !remaining.is_empty() {
        let index = (0..arity).find(|&index| {
            let mut strict = false;
            for edge in &remaining {
                let relation = edge.argument_relations[index];
                if relation == CoreDecreaseKind::Unknown {
                    return false;
                }
                strict |= relation.is_strict();
            }
            strict
        })?;
        remaining.retain(|edge| !edge.argument_relations[index].is_strict());
        measure.push(index);
    }
    Some(measure)
}

/// Orders recursive-edge evidence deterministically for reproducible reports.
fn edge_order(
    left: &CoreRecursiveCallEvidence,
    right: &CoreRecursiveCallEvidence,
) -> std::cmp::Ordering {
    left.caller
        .cmp(&right.caller)
        .then_with(|| left.caller_arity.cmp(&right.caller_arity))
        .then_with(|| left.callee.cmp(&right.callee))
        .then_with(|| left.callee_arity.cmp(&right.callee_arity))
        .then_with(|| left.argument_relations.cmp(&right.argument_relations))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Long chains must neither recurse on the host stack nor allocate a closure matrix.
    #[test]
    fn sparse_components_are_ordered_for_proof_propagation() {
        const FUNCTIONS: usize = 32_768;
        let mut graph = (0..FUNCTIONS)
            .map(|index| vec![(index + 1).min(FUNCTIONS - 1)])
            .collect::<Vec<_>>();
        graph[FUNCTIONS - 1].push(FUNCTIONS - 2);
        let ids = strongly_connected_components(&graph);
        assert!(ids[..FUNCTIONS - 1]
            .windows(2)
            .all(|pair| pair[0] < pair[1]));
        assert_eq!(ids[FUNCTIONS - 2], ids[FUNCTIONS - 1]);
    }
}
