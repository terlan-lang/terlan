//! Bound JSON nesting for expression trees in the private syntax cache.
//! Public syntax output and the normal decoder limits remain unchanged.

use crate::terlan_syntax::{
    SyntaxDeclarationPayload as Declaration, SyntaxExprOutput as Expr, SyntaxFunctionClauseOutput,
    SyntaxModuleOutput, SyntaxParamOutput,
};
use serde::{Deserialize, Serialize};

// Clauses and fields add more JSON containers per edge than ordinary calls.
// Limit both the recursive walk and the number of reconnectable segments.
// Deeper tails that exceed the decoder's limit still fall back to parsing.
const STRIDE: usize = 24;
const CUTS: usize = 9;

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) struct Segments {
    module: SyntaxModuleOutput,
    levels: [Vec<Expr>; CUTS],
}

impl Segments {
    pub(super) fn split(mut module: SyntaxModuleOutput) -> Self {
        let mut levels: [Vec<Expr>; CUTS] = Default::default();
        for index in 0..CUTS {
            let (previous, remaining) = levels.split_at_mut(index);
            let next = &mut remaining[0];
            boundary(&mut module, previous.last_mut(), |slot| {
                next.push(std::mem::replace(slot, Expr::placeholder()));
            });
            if next.is_empty() {
                break;
            }
        }
        Self { module, levels }
    }

    pub(super) fn restore(mut self) -> Option<SyntaxModuleOutput> {
        // Connect from the leaves up. Each pass visits only the parent
        // segment, never a subtree already reassembled on a previous pass.
        let placeholder = Expr::placeholder();
        for index in (0..CUTS).rev() {
            let (previous, remaining) = self.levels.split_at_mut(index);
            let mut next = remaining[0].drain(..);
            let mut valid = true;
            boundary(&mut self.module, previous.last_mut(), |slot| {
                if let Some(saved) = next.next().filter(|_| *slot == placeholder) {
                    *slot = saved;
                } else {
                    valid = false;
                }
            });
            if !valid || next.next().is_some() {
                return None;
            }
        }
        Some(self.module)
    }
}

fn boundary(
    module: &mut SyntaxModuleOutput,
    parents: Option<&mut Vec<Expr>>,
    mut visit: impl FnMut(&mut Expr),
) {
    fn walk(node: &mut Expr, depth: usize, visit: &mut dyn FnMut(&mut Expr)) {
        if depth == 0 {
            visit(node);
        } else {
            node.visit_children_mut(&mut |child| walk(child, depth - 1, visit));
        }
    }
    let mut root = |expr: &mut Expr| walk(expr, STRIDE, &mut visit);
    if let Some(parents) = parents {
        parents.iter_mut().for_each(root);
    } else {
        roots(module, &mut root);
    }
}

fn roots(module: &mut SyntaxModuleOutput, visit: &mut dyn FnMut(&mut Expr)) {
    fn params(items: &mut [SyntaxParamOutput], visit: &mut dyn FnMut(&mut Expr)) {
        for item in items {
            if let Some(expr) = &mut item.default {
                visit(expr);
            }
        }
    }
    fn bodies(clauses: &mut [SyntaxFunctionClauseOutput], visit: &mut dyn FnMut(&mut Expr)) {
        for clause in clauses {
            if let Some(guard) = &mut clause.guard {
                visit(guard);
            }
            visit(&mut clause.body);
        }
    }
    for declaration in &mut module.declarations {
        match &mut declaration.payload {
            Declaration::Function {
                params: args,
                clauses,
                ..
            }
            | Declaration::Method {
                params: args,
                clauses,
                ..
            } => {
                params(args, visit);
                bodies(clauses, visit);
            }
            Declaration::TraitImpl {
                methods, constants, ..
            } => {
                for method in methods {
                    params(&mut method.params, visit);
                    bodies(&mut method.clauses, visit);
                }
                for constant in constants {
                    visit(&mut constant.value);
                }
            }
            Declaration::Trait {
                methods, constants, ..
            } => {
                for method in methods {
                    params(&mut method.params, visit);
                    if let Some(default) = &mut method.default_body {
                        visit(default);
                    }
                }
                for constant in constants {
                    if let Some(default) = &mut constant.default {
                        visit(default);
                    }
                }
            }
            Declaration::Constructor { clauses, .. } => {
                for clause in clauses {
                    for param in &mut clause.params {
                        if let Some(default) = &mut param.default {
                            visit(default);
                        }
                    }
                    visit(&mut clause.body);
                }
            }
            Declaration::ConstFunction {
                params: args, body, ..
            } => {
                params(args, visit);
                visit(body);
            }
            Declaration::Constant { value, .. } => visit(value),
            Declaration::Type { valued_arms, .. } => {
                for arm in valued_arms {
                    visit(&mut arm.value);
                }
            }
            Declaration::Struct { fields, .. } => {
                for field in fields {
                    if let Some(expr) = &mut field.default {
                        visit(expr);
                    }
                }
            }
            Declaration::Template { props, .. } => {
                for prop in props {
                    if let Some(expr) = &mut prop.default {
                        visit(expr);
                    }
                }
            }
            Declaration::Import { .. }
            | Declaration::Export { .. }
            | Declaration::AnnotationSchema { .. }
            | Declaration::Config { .. }
            | Declaration::Raw { .. } => {}
        }
    }
}

#[cfg(test)]
#[path = "segments_test.rs"]
mod tests;
