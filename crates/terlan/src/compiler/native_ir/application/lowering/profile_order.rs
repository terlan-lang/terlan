//! Dependencies shared by call admission and suspension profile inference.

use super::*;

/// Include calls in deferred lambdas for closure reachability. The immediate
/// suspension graph intentionally stops at lambda creation.
pub(in crate::compiler::native_ir::application) struct ProfileDependencies {
    pub(in crate::compiler::native_ir::application) order: Vec<usize>,
    pub(super) calls: Vec<Vec<usize>>,
}

impl ProfileDependencies {
    pub(in crate::compiler::native_ir::application) fn collect(
        candidates: &[Candidate<'_>],
        selected: &[bool],
        resolvers: &HashMap<String, HashMap<CallIdentity, usize>>,
    ) -> Self {
        let mut calls = vec![Vec::new(); candidates.len()];
        for (index, candidate) in candidates.iter().enumerate() {
            if !selected[index] {
                continue;
            }
            let Some(body) = candidate
                .function
                .clauses
                .first()
                .and_then(|clause| clause.body.core_expr.as_ref())
            else {
                continue;
            };
            let resolver = &resolvers[&candidate.core.module];
            let targets = &mut calls[index];
            dynamic_targets::walk_calls(body, &mut |function, args| {
                if let Some(&target) = resolver.get(&(function.to_owned(), args.len())) {
                    if selected[target] {
                        targets.push(target);
                    }
                }
            });
            targets.sort_unstable();
            targets.dedup();
        }
        Self {
            order: dependency_order(&calls, selected),
            calls,
        }
    }
}

/// Preserve the existing depth-first postorder without consuming host stack
/// for long call chains. Cycles still require the recursive admission proof.
fn dependency_order(calls: &[Vec<usize>], selected: &[bool]) -> Vec<usize> {
    let mut seen = vec![false; calls.len()];
    let mut order = Vec::with_capacity(calls.len());
    let mut stack = Vec::new();
    for start in 0..calls.len() {
        if !selected[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push((start, calls[start].iter()));
        while let Some((index, remaining)) = stack.last_mut() {
            if let Some(&next) = remaining.next() {
                if !seen[next] {
                    seen[next] = true;
                    stack.push((next, calls[next].iter()));
                }
            } else {
                order.push(*index);
                stack.pop();
            }
        }
    }
    order
}

#[cfg(test)]
#[test]
fn profile_order_handles_shared_targets_cycles_and_long_chains() {
    let calls = [vec![1, 2], vec![2, 3], vec![1], vec![3], vec![], vec![1]];
    assert_eq!(
        dependency_order(&calls, &[true, true, true, true, false, true]),
        [2, 3, 1, 0, 5]
    );
    let mut chain = (1..20000).map(|next| vec![next]).collect::<Vec<_>>();
    chain.push(vec![]);
    let order = dependency_order(&chain, &vec![true; chain.len()]);
    assert!(order.into_iter().eq((0..chain.len()).rev()));
}
