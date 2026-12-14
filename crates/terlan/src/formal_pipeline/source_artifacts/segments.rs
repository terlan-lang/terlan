//! The public syntax format nests two JSON containers per child edge.
//! Store long chains as separate child lists in the private disk cache.
//! The normal JSON decoder, entry size and lossless round-trip checks apply.

use crate::terlan_syntax::{
    SyntaxDeclarationPayload as Declaration, SyntaxExprOutput as Expr, SyntaxModuleOutput,
};
use serde::{Deserialize, Serialize};

// A segment contributes 64 containers, leaving room for declaration metadata
// below the decoder's limit of 128. Larger artifacts can still miss.
const STRIDE: usize = 32;
const CUTS: usize = 3;

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) struct Segments {
    module: SyntaxModuleOutput,
    levels: [Vec<Vec<Expr>>; CUTS],
}

impl Segments {
    pub(super) fn split(mut module: SyntaxModuleOutput) -> Self {
        // Detach deepest first. Each boundary has one list per node, including
        // leaves, so no offsets or sentinel expression kinds are needed.
        let mut levels: [Vec<Vec<Expr>>; CUTS] = Default::default();
        for (index, lists) in levels.iter_mut().enumerate().rev() {
            boundary(&mut module, (index + 1) * STRIDE, |children| {
                lists.push(std::mem::take(children));
            });
        }
        Self { module, levels }
    }

    pub(super) fn restore(mut self) -> Option<SyntaxModuleOutput> {
        // Only attach at the fixed boundaries. Cache data cannot choose a
        // destination or increase the number of reconstruction passes.
        for (index, lists) in self.levels.into_iter().enumerate() {
            let mut lists = lists.into_iter();
            let mut valid = true;
            boundary(&mut self.module, (index + 1) * STRIDE, |children| {
                if let Some(saved) = lists.next().filter(|_| children.is_empty()) {
                    *children = saved;
                } else {
                    valid = false;
                }
            });
            if !valid || lists.next().is_some() {
                return None;
            }
        }
        Some(self.module)
    }
}

fn boundary(module: &mut SyntaxModuleOutput, depth: usize, mut visit: impl FnMut(&mut Vec<Expr>)) {
    fn walk(node: &mut Expr, depth: usize, visit: &mut dyn FnMut(&mut Vec<Expr>)) {
        if depth == 0 {
            visit(&mut node.children);
        } else {
            for child in &mut node.children {
                walk(child, depth - 1, visit);
            }
        }
    }
    let mut body = |expr: &mut Expr| walk(expr, depth, &mut visit);
    for declaration in &mut module.declarations {
        match &mut declaration.payload {
            Declaration::Function { clauses, .. } | Declaration::Method { clauses, .. } => {
                for clause in clauses {
                    body(&mut clause.body);
                }
            }
            Declaration::TraitImpl { methods, .. } => {
                for method in methods {
                    for clause in &mut method.clauses {
                        body(&mut clause.body);
                    }
                }
            }
            Declaration::Trait { methods, .. } => {
                for method in methods {
                    if let Some(default) = &mut method.default_body {
                        body(default);
                    }
                }
            }
            Declaration::Constructor { clauses, .. } => {
                for clause in clauses {
                    body(&mut clause.body);
                }
            }
            Declaration::ConstFunction { body: expr, .. }
            | Declaration::Constant { value: expr, .. } => body(expr),
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "segments_test.rs"]
mod tests;
