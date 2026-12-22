//! Exhaustive mutable traversal of checked expression children.

use super::{CoreExpr, CorePattern};

impl CoreExpr {
    /// Visit the patterns owned by this expression. The expression walker
    /// handles guards, bodies and all nested expressions separately.
    pub(crate) fn visit_patterns_mut(&mut self, mut visit: impl FnMut(&mut CorePattern)) {
        match self {
            Self::ListComprehension { generators, .. } => {
                for generator in generators {
                    visit(&mut generator.pattern);
                }
            }
            Self::Let { bindings, .. } => {
                for binding in bindings {
                    visit(&mut binding.pattern);
                }
            }
            Self::Case { clauses, .. } => {
                for clause in clauses {
                    visit(&mut clause.pattern);
                }
            }
            Self::Try {
                of_clauses,
                catch_clauses,
                ..
            } => {
                for clause in of_clauses.iter_mut().chain(catch_clauses) {
                    visit(&mut clause.pattern);
                }
            }
            _ => {}
        }
    }
}

impl CorePattern {
    /// Pattern identities can occur below aliases, lists and other owners.
    pub(crate) fn visit_mut(&mut self, visit: &mut impl FnMut(&mut Self)) {
        visit(self);
        match self {
            Self::Record { fields, .. } => {
                for field in fields {
                    field.value.visit_mut(visit);
                }
            }
            Self::Constructor { args, .. } | Self::Tuple(args) | Self::List(args) => {
                for arg in args {
                    arg.visit_mut(visit);
                }
            }
            Self::Alias { pattern, .. } => pattern.visit_mut(visit),
            Self::ListCons { head, tail } => {
                head.visit_mut(visit);
                tail.visit_mut(visit);
            }
            Self::Map(fields) => {
                for field in fields {
                    field.value.visit_mut(visit);
                }
            }
            Self::Wildcard
            | Self::Var(_)
            | Self::Int(_)
            | Self::Float(_)
            | Self::String(_)
            | Self::StringPattern(_)
            | Self::Atom(_)
            | Self::BinaryLayout { .. } => {}
        }
    }
}

/// Visits each expression after its children, including guards and cleanup paths.
pub(crate) fn visit_core_expr_mut(expr: &mut CoreExpr, visit: &mut impl FnMut(&mut CoreExpr)) {
    visit_core_expr_children_mut(expr, &mut |child| visit_core_expr_mut(child, visit));
    visit(expr);
}

/// Visits immediate children once; scope-aware passes own the recursion.
pub(crate) fn visit_core_expr_children_mut(
    expr: &mut CoreExpr,
    visit: &mut impl FnMut(&mut CoreExpr),
) {
    match expr {
        CoreExpr::Call { args, .. }
        | CoreExpr::RemoteCall { args, .. }
        | CoreExpr::ConstructorCall { args, .. }
        | CoreExpr::Intrinsic(super::CoreIntrinsicCall { args, .. }) => {
            for arg in args {
                visit(arg);
            }
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. }
        | CoreExpr::FunctionCall {
            callee: receiver,
            args,
        } => {
            visit(receiver);
            for arg in args {
                visit(arg);
            }
        }
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            for item in items {
                visit(item);
            }
        }
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        }
        | CoreExpr::BinaryOp {
            left: head,
            right: tail,
            ..
        } => {
            visit(head);
            visit(tail);
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                visit(&mut field.value);
            }
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                visit(&mut field.value);
            }
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            visit(base);
            for field in fields {
                visit(&mut field.value);
            }
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::Cast { expr: base, .. }
        | CoreExpr::UnaryOp { operand: base, .. }
        | CoreExpr::Lam { body: base, .. } => visit(base),
        CoreExpr::Let { bindings, body } => {
            for binding in bindings {
                visit(&mut binding.value);
            }
            visit(body);
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                visit(&mut clause.condition);
                visit(&mut clause.body);
            }
        }
        CoreExpr::Case { scrutinee, clauses } => {
            visit(scrutinee);
            for clause in clauses {
                if let Some(guard) = &mut clause.guard {
                    visit(guard);
                }
                visit(&mut clause.body);
            }
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            for arg in args {
                visit(arg);
            }
            visit(record);
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            visit(expr);
            for generator in generators {
                visit(&mut generator.source);
            }
            for guard in guards {
                visit(guard);
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            visit(body);
            for clause in of_clauses.iter_mut().chain(catch_clauses) {
                if let Some(guard) = &mut clause.guard {
                    visit(guard);
                }
                visit(&mut clause.body);
            }
            if let Some(after) = after_clause {
                visit(&mut after.trigger);
                visit(&mut after.body);
            }
        }
        CoreExpr::SqlQuery { parameters, .. } => {
            for parameter in parameters {
                visit(parameter);
            }
        }
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
}
