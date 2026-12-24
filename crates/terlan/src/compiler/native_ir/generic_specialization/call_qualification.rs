//! Resolve local callable names before a template moves into another module.

use super::*;
use crate::terlan_typeck::{visit_core_expr_children_mut, CoreCaseClause};

/// All overloads share a name. A binding hides them together, while a direct
/// call must still match a declared arity. Borrow both indexes once per module.
pub(super) struct LocalCalls<'a> {
    visible: HashSet<&'a str>,
    signatures: HashSet<(&'a str, usize)>,
    hidden: Vec<&'a str>,
}

impl<'a> LocalCalls<'a> {
    pub(super) fn new(functions: &'a [CoreFunction]) -> Self {
        Self {
            visible: functions.iter().map(|f| f.name.as_str()).collect(),
            signatures: functions
                .iter()
                .map(|f| (f.name.as_str(), f.arity))
                .collect(),
            hidden: Vec::new(),
        }
    }

    fn hide(&mut self, name: &str) {
        // A second shadow cannot restore the first one when its scope ends.
        if let Some(name) = self.visible.take(name) {
            self.hidden.push(name);
        }
    }

    fn bind(&mut self, pattern: &CorePattern) {
        pattern.visit_bindings(|name, _| self.hide(name));
    }

    fn restore(&mut self, depth: usize) {
        self.visible.extend(self.hidden.drain(depth..));
    }

    pub(super) fn qualify(
        &mut self,
        function: &mut CoreFunction,
        module: &str,
        constructors: &HashSet<String>,
    ) {
        for param in &function.params {
            self.hide(&param.name);
        }
        let depth = self.hidden.len();
        for clause in &mut function.clauses {
            for pattern in clause.core_patterns.iter().flatten() {
                self.bind(pattern);
            }
            for summary in clause
                .guard
                .iter_mut()
                .chain(std::iter::once(&mut clause.body))
            {
                if let Some(expr) = &mut summary.core_expr {
                    self.expr(expr, module, constructors);
                }
            }
            self.restore(depth);
        }
        self.restore(0);
    }

    fn arm(&mut self, clause: &mut CoreCaseClause, module: &str, constructors: &HashSet<String>) {
        let depth = self.hidden.len();
        self.bind(&clause.pattern);
        if let Some(guard) = &mut clause.guard {
            self.expr(guard, module, constructors);
        }
        self.expr(&mut clause.body, module, constructors);
        self.restore(depth);
    }

    fn expr(&mut self, expr: &mut CoreExpr, module: &str, constructors: &HashSet<String>) {
        let depth = self.hidden.len();
        match expr {
            CoreExpr::Var(name) => {
                if !name.contains('.') && self.visible.contains(name.as_str()) {
                    *name = format!("{module}.{name}");
                }
            }
            CoreExpr::Call { function, args, .. } => {
                if !function.contains('.')
                    && self.visible.contains(function.as_str())
                    && self.signatures.contains(&(function.as_str(), args.len()))
                {
                    *function = format!("{module}.{function}");
                }
                for arg in args {
                    self.expr(arg, module, constructors);
                }
            }
            CoreExpr::ConstructorCall {
                constructor,
                constructor_identity,
                args,
                ..
            } => {
                let identity = constructor_identity.as_deref().unwrap_or(constructor);
                if !identity.contains('.') && constructors.contains(identity) {
                    *constructor_identity = Some(format!("{module}.{identity}"));
                }
                for arg in args {
                    self.expr(arg, module, constructors);
                }
            }
            CoreExpr::Lam { params, body, .. } => {
                for pattern in params {
                    self.bind(pattern);
                }
                self.expr(body, module, constructors);
                self.restore(depth);
            }
            CoreExpr::Let { bindings, body } => {
                for binding in bindings {
                    self.expr(&mut binding.value, module, constructors);
                    self.bind(&binding.pattern);
                }
                self.expr(body, module, constructors);
                self.restore(depth);
            }
            CoreExpr::Case { scrutinee, clauses } => {
                self.expr(scrutinee, module, constructors);
                for clause in clauses {
                    self.arm(clause, module, constructors);
                }
            }
            CoreExpr::Try {
                body,
                of_clauses,
                catch_clauses,
                after_clause,
            } => {
                self.expr(body, module, constructors);
                for clause in of_clauses.iter_mut().chain(catch_clauses) {
                    self.arm(clause, module, constructors);
                }
                if let Some(after) = after_clause {
                    self.expr(&mut after.trigger, module, constructors);
                    self.expr(&mut after.body, module, constructors);
                }
            }
            CoreExpr::ListComprehension {
                expr,
                generators,
                guards,
                ..
            } => {
                for generator in generators {
                    self.expr(&mut generator.source, module, constructors);
                    self.bind(&generator.pattern);
                }
                for guard in guards {
                    self.expr(guard, module, constructors);
                }
                self.expr(expr, module, constructors);
                self.restore(depth);
            }
            _ => visit_core_expr_children_mut(expr, &mut |child| {
                self.expr(child, module, constructors)
            }),
        }
    }
}
