//! Shared call graph analysis for CoreIR proofs and native recursion.

/// Iterative Kosaraju traversal assigns components in topological order.
/// Every inter-component call points to a larger ID, so a descending
/// traversal has evidence for every outgoing call before proving its caller.
pub(crate) fn strongly_connected_components(graph: &[Vec<usize>]) -> Vec<usize> {
    let mut visited = vec![false; graph.len()];
    let mut finish_order = Vec::with_capacity(graph.len());
    for start in 0..graph.len() {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let mut stack = vec![(start, 0_usize)];
        while let Some((node, edge)) = stack.last_mut() {
            if *edge < graph[*node].len() {
                let next = graph[*node][*edge];
                *edge = edge.saturating_add(1);
                if !visited[next] {
                    visited[next] = true;
                    stack.push((next, 0));
                }
            } else {
                finish_order.push(*node);
                stack.pop();
            }
        }
    }

    let mut reverse = vec![Vec::new(); graph.len()];
    for (source, targets) in graph.iter().enumerate() {
        for target in targets {
            reverse[*target].push(source);
        }
    }
    for predecessors in &mut reverse {
        // Sources were visited in ascending order.
        predecessors.dedup();
    }

    let mut components = vec![usize::MAX; graph.len()];
    let mut component = 0_usize;
    while let Some(start) = finish_order.pop() {
        if components[start] != usize::MAX {
            continue;
        }
        components[start] = component;
        let mut stack = vec![start];
        while let Some(node) = stack.pop() {
            for predecessor in &reverse[node] {
                if components[*predecessor] == usize::MAX {
                    components[*predecessor] = component;
                    stack.push(*predecessor);
                }
            }
        }
        component = component.saturating_add(1);
    }
    components
}
