//! Lexical substitution for captured locals and statically named callbacks.

use crate::terlan_typeck::{
    visit_core_expr_children_mut, CoreCaseClause, CoreExpr, CoreModule, CorePattern,
};
use std::collections::{HashMap, HashSet};

/// Renames free variables while preserving sequential lexical shadowing.
pub(in super::super) fn rename_free_variables(
    expr: &CoreExpr,
    renames: &HashMap<String, String>,
    bound: &mut HashSet<String>,
) -> CoreExpr {
    let mut result = expr.clone();
    if !renames.is_empty() {
        let scope = Scope {
            bound: bound.clone(),
            ..Scope::default()
        };
        Rewrite::Captures(renames).walk(&mut result, &scope);
    }
    result
}

#[derive(Clone)]
struct Target {
    module: String,
    function: String,
    arity: usize,
}

impl Target {
    fn qualified(&self) -> String {
        format!("{}.{}", self.module, self.function)
    }
}

#[derive(Default, Clone)]
struct Scope {
    bound: HashSet<String>,
    aliases: HashMap<String, Target>,
    shadows: HashMap<String, String>,
}

impl Scope {
    fn bind(&mut self, pattern: &CorePattern) {
        pattern.visit_bindings(|name, _| {
            self.bound.insert(name.to_owned());
            self.aliases.remove(name);
        });
    }
}

/// A declaration with open inputs has no single storage signature. Keep
/// its identity at each use until the caller supplies the concrete domain.
/// Only a bare declaration can be substituted. A factory, lambda or other
/// computed value remains a single evaluated binding.
pub(in super::super) fn resolve_open_aliases(
    cores: &mut [CoreModule],
    targets: &HashMap<String, usize>,
) {
    if targets.is_empty() {
        return;
    }
    for core in cores {
        let rewrite = Rewrite::Open {
            module: &core.module,
            targets,
        };
        for function in &mut core.functions {
            for clause in &mut function.clauses {
                let guard = clause
                    .guard
                    .as_mut()
                    .and_then(|guard| guard.core_expr.as_mut());
                for expr in guard.into_iter().chain(clause.body.core_expr.as_mut()) {
                    let mut candidate = false;
                    crate::terlan_typeck::visit_core_expr_mut(expr, &mut |node| {
                        if let CoreExpr::Let { bindings, .. } = node {
                            candidate |= bindings.iter().any(|binding| {
                                matches!(binding.pattern, CorePattern::Var(_))
                                    && rewrite.target(&binding.value).is_some()
                            });
                        }
                    });
                    if !candidate {
                        continue;
                    }
                    let mut scope = Scope::default();
                    scope
                        .bound
                        .extend(function.params.iter().map(|p| p.name.clone()));
                    for pattern in clause.core_patterns.iter().flatten() {
                        scope.bind(pattern);
                    }
                    rewrite.walk(expr, &scope);
                }
            }
        }
    }
}

/// Resolve named values inside products and control flow using the same
/// lexical boundaries as static alias substitution. Do not remove lets or
/// turn a computed callback into a direct call.
pub(in super::super) fn resolve_named_values(
    expr: &mut CoreExpr,
    module: &str,
    arities: &HashMap<String, Option<usize>>,
    variables: &super::super::VariableTypes,
) {
    let scope = Scope {
        bound: variables.keys().cloned().collect(),
        ..Scope::default()
    };
    Rewrite::Values { module, arities }.walk(expr, &scope);
}

/// A suspended initializer can move into its caller's continuation. Resolve
/// shadowed locals before that move, while each pattern's scope is explicit.
/// Keep parameter names stable for the incoming native signature.
pub(in super::super) fn protect_suspending_scopes(expr: &mut CoreExpr, parameters: &[String]) {
    let scope = Scope {
        bound: parameters.iter().cloned().collect(),
        ..Scope::default()
    };
    Rewrite::Suspension(std::cell::Cell::new(0)).walk(expr, &scope);
}

enum Rewrite<'a> {
    Suspension(std::cell::Cell<usize>),
    Values {
        module: &'a str,
        arities: &'a HashMap<String, Option<usize>>,
    },
    Captures(&'a HashMap<String, String>),
    Open {
        module: &'a str,
        targets: &'a HashMap<String, usize>,
    },
}

impl Rewrite<'_> {
    fn target(&self, expr: &CoreExpr) -> Option<Target> {
        let Self::Open { module, targets } = self else {
            return None;
        };
        let (provider, name, arity) = match expr {
            CoreExpr::Var(name) => {
                let (provider, name) = name.rsplit_once('.').unwrap_or((module, name));
                (provider, name, None)
            }
            CoreExpr::RemoteFunRef {
                module,
                function,
                arity,
            } => (module.as_str(), function.as_str(), Some(*arity)),
            _ => return None,
        };
        let expected = *targets.get(&format!("{provider}.{name}"))?;
        if arity.is_some_and(|arity| arity != expected) {
            return None;
        }
        Some(Target {
            module: provider.to_owned(),
            function: name.to_owned(),
            arity: expected,
        })
    }

    fn bind(&self, pattern: &mut CorePattern, scope: &mut Scope) {
        let Self::Suspension(ordinal) = self else {
            scope.bind(pattern);
            return;
        };
        let mut bind = |name: &mut String| {
            if name == "_" || scope.bound.insert(name.clone()) {
                return;
            }
            let index = ordinal.get();
            ordinal.set(index + 1);
            let fresh = format!("$native_shadow_{index}");
            scope
                .shadows
                .insert(std::mem::replace(name, fresh.clone()), fresh);
        };
        pattern.visit_mut(&mut |node| match node {
            CorePattern::Var(name) | CorePattern::Alias { alias: name, .. } => bind(name),
            CorePattern::BinaryLayout { fields, .. } => {
                for field in fields {
                    bind(&mut field.name);
                }
            }
            CorePattern::StringPattern(segments) => {
                for segment in segments {
                    if let crate::terlan_typeck::CoreStringPatternSegment::Capture(capture) =
                        segment
                    {
                        bind(&mut capture.name);
                    }
                }
            }
            _ => {}
        });
    }

    fn rename_read(&self, name: &mut String, scope: &Scope) {
        let replacement = match self {
            Self::Captures(renames) if !scope.bound.contains(name) => renames.get(name),
            Self::Suspension(_) => scope.shadows.get(name),
            _ => None,
        };
        if let Some(new) = replacement {
            name.clone_from(new);
        }
    }

    fn clauses(&self, clauses: &mut [CoreCaseClause], scope: &Scope) {
        for clause in clauses {
            let mut local = scope.clone();
            self.bind(&mut clause.pattern, &mut local);
            if let Some(guard) = &mut clause.guard {
                self.walk(guard, &local);
            }
            self.walk(&mut clause.body, &local);
        }
    }

    fn walk(&self, expr: &mut CoreExpr, scope: &Scope) {
        match expr {
            CoreExpr::Var(name) => {
                if let Some(target) = scope.aliases.get(name) {
                    *expr = CoreExpr::RemoteFunRef {
                        module: target.module.clone(),
                        function: target.function.clone(),
                        arity: target.arity,
                    };
                } else if let Self::Values { module, arities } = self {
                    if scope.bound.contains(name)
                        || crate::terlan_typeck::CoreType::implicit_value(name).is_some()
                    {
                        return;
                    }
                    let (owner, function) = name.rsplit_once('.').unwrap_or((module, name));
                    if let Some(Some(arity)) = arities.get(&format!("{owner}.{function}")) {
                        *expr = CoreExpr::RemoteFunRef {
                            module: owner.to_owned(),
                            function: function.to_owned(),
                            arity: *arity,
                        };
                    }
                } else {
                    self.rename_read(name, scope);
                }
            }
            CoreExpr::Call { function, args, .. } => {
                if let Some(target) = scope.aliases.get(function) {
                    *function = target.qualified();
                } else {
                    self.rename_read(function, scope);
                }
                for arg in args {
                    self.walk(arg, scope);
                }
            }
            CoreExpr::FunctionCall { callee, args } => {
                for arg in args.iter_mut() {
                    self.walk(arg, scope);
                }
                if let CoreExpr::Var(name) = callee.as_ref() {
                    if let Some(target) = scope.aliases.get(name) {
                        *expr = CoreExpr::Call {
                            function: target.qualified(),
                            type_args: Vec::new(),
                            args: std::mem::take(args),
                        };
                        return;
                    }
                }
                self.walk(callee, scope);
            }
            CoreExpr::Let { bindings, body } => {
                let mut local = scope.clone();
                bindings.retain_mut(|binding| {
                    self.walk(&mut binding.value, &local);
                    let shadowed =
                        matches!(&binding.value, CoreExpr::Var(name) if local.bound.contains(name));
                    let target = (!shadowed).then(|| self.target(&binding.value)).flatten();
                    self.bind(&mut binding.pattern, &mut local);
                    if let (CorePattern::Var(name), Some(target)) = (&binding.pattern, target) {
                        local.aliases.insert(name.clone(), target);
                        return false;
                    }
                    true
                });
                self.walk(body, &local);
                if bindings.is_empty() && matches!(self, Self::Open { .. }) {
                    *expr = *std::mem::replace(body, Box::new(CoreExpr::Atom("Unit".into())));
                }
            }
            CoreExpr::Lam { params, body, .. } => {
                let mut local = scope.clone();
                for pattern in params {
                    self.bind(pattern, &mut local);
                }
                self.walk(body, &local);
            }
            CoreExpr::ListComprehension {
                expr,
                generators,
                guards,
                ..
            } => {
                let mut local = scope.clone();
                for generator in generators {
                    self.walk(&mut generator.source, &local);
                    self.bind(&mut generator.pattern, &mut local);
                }
                for guard in guards {
                    self.walk(guard, &local);
                }
                self.walk(expr, &local);
            }
            CoreExpr::Case { scrutinee, clauses } => {
                self.walk(scrutinee, scope);
                self.clauses(clauses, scope);
            }
            CoreExpr::Try {
                body,
                of_clauses,
                catch_clauses,
                after_clause,
            } => {
                self.walk(body, scope);
                self.clauses(of_clauses, scope);
                self.clauses(catch_clauses, scope);
                if let Some(after) = after_clause {
                    self.walk(&mut after.trigger, scope);
                    self.walk(&mut after.body, scope);
                }
            }
            _ => visit_core_expr_children_mut(expr, &mut |child| self.walk(child, scope)),
        }
    }
}

pub(super) fn bind_static_pattern(pattern: &CorePattern, bound: &mut HashSet<String>) {
    pattern.visit_bindings(|name, _| {
        bound.insert(name.to_owned());
    });
}
