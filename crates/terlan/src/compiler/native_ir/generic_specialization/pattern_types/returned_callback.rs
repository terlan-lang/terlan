//! Recover open callable inputs from checked uses in the same lexical scope.

use super::super::{
    bind_pattern_types_with_templates, contains_generic_parameter, generic_template, infer_type,
    substitute, unify, CallableTemplates,
};
use crate::compiler::native_ir::{
    application::dynamic_targets::walk_while, collection_intrinsic_specialization::bind_generator,
    free_variables,
};
use crate::terlan_typeck::{CoreCaseClause, CoreExpr, CoreLetBinding, CorePattern, CoreType};
use std::collections::{HashMap, HashSet};

type Locals = HashMap<String, CoreType>;

/// List expansion runs before specialization and needs the same callable
/// result. Only specialization writes the inferred storage arguments.
pub(in crate::compiler::native_ir) fn resolve_returned_callback(
    binding: &CoreLetBinding,
    rest: &[CoreLetBinding],
    body: &CoreExpr,
    before: Option<&CoreType>,
    variables: &Locals,
    templates: &CallableTemplates,
    module: &str,
) -> Option<(CoreType, Vec<CoreType>)> {
    infer_returned_callback(
        binding,
        rest,
        body,
        variables,
        |function, arity| {
            let template = generic_template(templates, module, function, arity)?;
            let result = before.or(template.core_return_type.as_ref())?;
            Some((&template.generic_params, result))
        },
        |actual, locals| infer_type(actual, locals, templates, module),
        |pattern, ty, locals| {
            bind_pattern_types_with_templates(pattern, ty, locals, templates, module)
        },
    )
}

/// Resolve a generic factory's still-open callable result from a later
/// invocation. Never replace explicit type arguments or override a generic
/// that an ordinary value argument can already determine. Use the actual
/// Core argument types so nominal owners and nested text layouts survive.
pub(in crate::compiler::native_ir) fn infer_returned_callback<'a>(
    binding: &CoreLetBinding,
    rest: &[CoreLetBinding],
    body: &CoreExpr,
    variables: &Locals,
    signature: impl FnOnce(&str, usize) -> Option<(&'a [String], &'a CoreType)>,
    mut infer: impl FnMut(&CoreExpr, &Locals) -> Option<CoreType>,
    bind: impl Fn(&CorePattern, &CoreType, &mut Locals),
) -> Option<(CoreType, Vec<CoreType>)> {
    let CorePattern::Var(name) = &binding.pattern else {
        return None;
    };
    let (function, type_args, args) = match &binding.value {
        CoreExpr::Call {
            function,
            type_args,
            args,
        } => (
            std::borrow::Cow::Borrowed(function.as_str()),
            type_args,
            args,
        ),
        CoreExpr::RemoteCall {
            module,
            function,
            type_args,
            args,
        } => (
            std::borrow::Cow::Owned(format!("{module}.{function}")),
            type_args,
            args,
        ),
        _ => return None,
    };
    if !type_args.is_empty() || !args.iter().any(|arg| matches!(arg, CoreExpr::Lam { .. })) {
        return None;
    }
    let (generics, result) = signature(&function, args.len())?;
    let CoreType::Arrow { params, .. } = result else {
        return None;
    };
    if generics.is_empty() || !contains_generic_parameter(result, generics) {
        return None;
    }

    let scope = Scope {
        aliases: HashSet::from([name.as_str()]),
        visible: Vec::new(),
    };
    let (actuals, scope) = scope.sequence(rest, body)?;
    if actuals.len() != params.len() {
        return None;
    }
    let mut values = HashMap::new();
    for (param, actual) in params.iter().zip(actuals) {
        let ty = scope.input(actual, name, variables, &mut infer, &bind)?;
        if ty.contains_deferred() || contains_generic_parameter(&ty, generics) {
            return None;
        }
        unify(param, &ty, generics, &mut values).ok()?;
    }
    let arguments = generics
        .iter()
        .map(|name| values.get(name).cloned())
        .collect::<Option<Vec<_>>>()?;
    Some((substitute(result, generics, &values), arguments))
}

#[derive(Clone, Copy)]
enum Producer<'a> {
    Value(&'a CoreExpr),
    Generator(&'a CoreExpr),
    Parameter(Option<&'a CoreType>),
}

/// Each binding retains its producer for type queries only. A missing
/// producer still hides the previous name and cannot supply type evidence.
#[derive(Clone)]
struct Scope<'a> {
    aliases: HashSet<&'a str>,
    visible: Vec<(&'a CorePattern, Producer<'a>)>,
}

type Invocation<'a> = (&'a [CoreExpr], Scope<'a>);

impl<'a> Scope<'a> {
    fn bind(&mut self, pattern: &'a CorePattern, value: Producer<'a>) {
        let copy = matches!(value, Producer::Value(CoreExpr::Var(id)) if self.aliases.contains(id.as_str()));
        pattern.visit_bindings(|id, _| {
            self.aliases.remove(id);
        });
        if let (true, CorePattern::Var(alias)) = (copy, pattern) {
            self.aliases.insert(alias);
        }
        self.visible.push((pattern, value));
    }

    fn sequence(
        mut self,
        bindings: &'a [CoreLetBinding],
        body: &'a CoreExpr,
    ) -> Option<Invocation<'a>> {
        for binding in bindings {
            if let Some(found) = self.find(&binding.value) {
                return Some(found);
            }
            self.bind(&binding.pattern, Producer::Value(&binding.value));
            if self.aliases.is_empty() {
                return None;
            }
        }
        self.find(body)
    }

    fn clauses(
        &self,
        clauses: &'a [CoreCaseClause],
        producer: Producer<'a>,
    ) -> Option<Invocation<'a>> {
        clauses.iter().find_map(|clause| {
            let mut arm = self.clone();
            arm.bind(&clause.pattern, producer);
            clause
                .guard
                .as_ref()
                .and_then(|guard| arm.find(guard))
                .or_else(|| arm.find(&clause.body))
        })
    }

    fn find(&self, expr: &'a CoreExpr) -> Option<Invocation<'a>> {
        if self.aliases.is_empty() {
            return None;
        }
        let mut found = None;
        walk_while(expr, &mut |node| {
            if found.is_some() {
                return false;
            }
            found = match node {
                CoreExpr::Call { function, args, .. }
                    if self.aliases.contains(function.as_str()) =>
                {
                    Some((args.as_slice(), self.clone()))
                }
                CoreExpr::FunctionCall { callee, args } if matches!(callee.as_ref(), CoreExpr::Var(id) if self.aliases.contains(id.as_str())) => {
                    Some((args.as_slice(), self.clone()))
                }
                CoreExpr::Let { bindings, body } => self.clone().sequence(bindings, body),
                CoreExpr::Case { scrutinee, clauses } => self
                    .find(scrutinee)
                    .or_else(|| self.clauses(clauses, Producer::Value(scrutinee))),
                CoreExpr::Try {
                    body,
                    of_clauses,
                    catch_clauses,
                    after_clause,
                } => self
                    .find(body)
                    .or_else(|| self.clauses(of_clauses, Producer::Value(body)))
                    .or_else(|| {
                        self.clauses(
                            catch_clauses,
                            Producer::Parameter(Some(CoreType::FAILURE_STATUS)),
                        )
                    })
                    .or_else(|| {
                        after_clause.as_ref().and_then(|after| {
                            self.find(&after.trigger).or_else(|| self.find(&after.body))
                        })
                    }),
                CoreExpr::Lam {
                    params,
                    body,
                    parameter_types,
                } => {
                    let mut local = self.clone();
                    for (i, pattern) in params.iter().enumerate() {
                        local.bind(
                            pattern,
                            Producer::Parameter(parameter_types.get(i).and_then(Option::as_ref)),
                        );
                    }
                    local.find(body)
                }
                CoreExpr::ListComprehension {
                    expr,
                    generators,
                    guards,
                    ..
                } => {
                    let mut local = self.clone();
                    generators
                        .iter()
                        .find_map(|generator| {
                            let found = local.find(&generator.source);
                            local.bind(&generator.pattern, Producer::Generator(&generator.source));
                            found
                        })
                        .or_else(|| guards.iter().find_map(|guard| local.find(guard)))
                        .or_else(|| local.find(expr))
                }
                _ => return true,
            };
            false
        });
        found
    }

    /// Reuse the active pass's type and pattern rules for precisely the
    /// bindings read by this argument. Querying the source does not emit it.
    fn input(
        &self,
        actual: &CoreExpr,
        callback: &str,
        variables: &Locals,
        infer: &mut impl FnMut(&CoreExpr, &Locals) -> Option<CoreType>,
        bind: &impl Fn(&CorePattern, &CoreType, &mut Locals),
    ) -> Option<CoreType> {
        let mut reads = free_variables(actual);
        let mut needed = Vec::new();
        for &(pattern, producer) in self.visible.iter().rev() {
            let mut used = false;
            pattern.visit_bindings(|name, _| {
                used |= reads.remove(name);
            });
            if used {
                if let Producer::Value(value) | Producer::Generator(value) = producer {
                    reads.extend(free_variables(value));
                }
                needed.push((pattern, producer));
            }
        }
        if reads.contains(callback) {
            return None;
        }
        if needed.is_empty() {
            return infer(actual, variables);
        }
        let mut locals = variables.clone();
        for (pattern, producer) in needed.into_iter().rev() {
            let ty = match producer {
                Producer::Value(value) => infer(value, &locals)?,
                Producer::Parameter(ty) => ty?.clone(),
                Producer::Generator(source) => {
                    let source = infer(source, &locals)?;
                    bind_generator(pattern, Some(&source), &mut locals)?;
                    continue;
                }
            };
            pattern.visit_bindings(|name, _| {
                locals.remove(name);
            });
            bind(pattern, &ty, &mut locals);
        }
        infer(actual, &locals)
    }
}
