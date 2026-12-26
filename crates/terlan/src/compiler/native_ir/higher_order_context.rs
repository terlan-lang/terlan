//! Call-site contexts for private higher-order application helpers.

use std::collections::HashMap;

use crate::terlan_typeck::{CoreExpr, CoreFunction, CoreModule, CoreType};
use terlan_runtime_abi::{BoundaryError, ErrorDomain};

use super::application::dynamic_targets::{walk_expressions, QualifiedReferences};
use super::LocalFunctionIdentity as FunctionIdentity;

fn specialization_error(rendered: impl Into<String>) -> BoundaryError {
    BoundaryError::message(
        ErrorDomain::NativeIrEmission,
        "specialize higher-order contexts",
        rendered,
    )
}

/// Clones private higher-order call chains by source call site.
///
/// Type monomorphization alone merges every callback with the same signature
/// into one recursive worker. That is too imprecise for suspension profiling:
/// an unrelated nested callback can make an otherwise finite worker appear
/// recursively re-entrant. A call-site clone preserves ordinary closure
/// values and ownership while giving closed-world target analysis a precise
/// function identity. Direct recursion within a clone closes back to the same
/// clone instead of generating an unbounded chain.
pub(super) fn specialize_higher_order_contexts(
    core: &mut CoreModule,
    budget: &mut super::specialization_budget::SpecializationBudget,
    qualified: Option<&QualifiedReferences>,
) -> Result<(), BoundaryError> {
    let mut helpers = core
        .functions
        .iter()
        .filter(|function| !function.public && has_callable_parameter(function))
        .map(|function| ((function.name.clone(), function.arity), function.clone()))
        .collect::<HashMap<_, _>>();
    if helpers.is_empty() {
        return Ok(());
    }
    if let Some(qualified) = qualified {
        reuse_single_contexts(core, qualified, &mut helpers);
        if helpers.is_empty() {
            return Ok(());
        }
    }
    let mut specializer = ContextSpecializer {
        module: core.module.clone(),
        helpers,
        active: Vec::new(),
        generated: Vec::new(),
        ordinal: 0,
        budget,
    };
    for function in &mut core.functions {
        if specializer
            .helpers
            .contains_key(&(function.name.clone(), function.arity))
        {
            continue;
        }
        specializer.rewrite_function(function)?;
    }
    core.functions.extend(specializer.generated);
    Ok(())
}

/// A monomorphized callback helper with one direct caller already has an
/// isolated context when its caller cannot be cloned. Keep the original body
/// and process its outgoing calls normally. A shared caller, an escaping value
/// or a cycle must never propagate this property to a child.
fn reuse_single_contexts(
    core: &CoreModule,
    qualified: &QualifiedReferences,
    helpers: &mut HashMap<FunctionIdentity, CoreFunction>,
) {
    let mut callers = HashMap::new();
    let mut escaped = std::collections::HashSet::new();
    for (index, function) in core.functions.iter().enumerate() {
        for clause in &function.clauses {
            let guard = clause
                .guard
                .as_ref()
                .and_then(|guard| guard.core_expr.as_ref());
            for expr in guard.into_iter().chain(clause.body.core_expr.as_ref()) {
                walk_expressions(expr, &mut |node| match node {
                    CoreExpr::Call { function, args, .. }
                        if function.starts_with("$aot_generic_") =>
                    {
                        callers
                            .entry((function.clone(), args.len()))
                            .and_modify(|owner| *owner = None)
                            .or_insert(Some(index));
                    }
                    CoreExpr::Var(name) if name.starts_with("$aot_generic_") => {
                        escaped.insert(name.clone());
                    }
                    _ => {}
                });
            }
        }
    }
    let mut children = vec![Vec::new(); core.functions.len()];
    let mut roots = Vec::new();
    for (index, function) in core.functions.iter().enumerate() {
        let id = (function.name.clone(), function.arity);
        if !helpers.contains_key(&id) {
            roots.push(index);
        } else if let Some(Some(owner)) = callers.get(&id) {
            if !escaped.contains(&id.0)
                && !qualified.contains(&format!("{}.{}", core.module, id.0), id.1)
            {
                children[*owner].push(index);
            }
        }
    }
    while let Some(parent) = roots.pop() {
        for &index in &children[parent] {
            let function = &core.functions[index];
            helpers.remove(&(function.name.clone(), function.arity));
            roots.push(index);
        }
    }
}

struct ContextSpecializer<'a> {
    module: String,
    helpers: HashMap<FunctionIdentity, CoreFunction>,
    active: Vec<(FunctionIdentity, String)>,
    generated: Vec<CoreFunction>,
    ordinal: usize,
    budget: &'a mut super::specialization_budget::SpecializationBudget,
}

impl ContextSpecializer<'_> {
    fn rewrite_function(&mut self, function: &mut CoreFunction) -> Result<(), BoundaryError> {
        for clause in &mut function.clauses {
            if let Some(body) = clause.body.core_expr.as_mut() {
                self.rewrite(body)?;
            }
        }
        Ok(())
    }

    fn rewrite(&mut self, expr: &mut CoreExpr) -> Result<(), BoundaryError> {
        match expr {
            CoreExpr::Call { function, args, .. } => {
                for argument in args.iter_mut() {
                    self.rewrite(argument)?;
                }
                let identity = (function.clone(), args.len());
                if self.helpers.contains_key(&identity) {
                    *function = self.context_clone(identity)?;
                }
            }
            CoreExpr::RemoteCall { args, .. }
            | CoreExpr::ConstructorCall { args, .. }
            | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => {
                for argument in args {
                    self.rewrite(argument)?;
                }
            }
            CoreExpr::MutableReceiverCall { receiver, args, .. }
            | CoreExpr::FunctionCall {
                callee: receiver,
                args,
            } => {
                self.rewrite(receiver)?;
                for argument in args {
                    self.rewrite(argument)?;
                }
            }
            CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
                for item in items {
                    self.rewrite(item)?;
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
                self.rewrite(head)?;
                self.rewrite(tail)?;
            }
            CoreExpr::Map(fields) => {
                for field in fields {
                    self.rewrite(&mut field.value)?;
                }
            }
            CoreExpr::RecordConstruct { fields, .. }
            | CoreExpr::TemplateInstantiate { fields, .. } => {
                for field in fields {
                    self.rewrite(&mut field.value)?;
                }
            }
            CoreExpr::RecordUpdate { base, fields, .. } => {
                self.rewrite(base)?;
                for field in fields {
                    self.rewrite(&mut field.value)?;
                }
            }
            CoreExpr::FieldAccess { base, .. }
            | CoreExpr::RecordAccess { base, .. }
            | CoreExpr::Cast { expr: base, .. }
            | CoreExpr::UnaryOp { operand: base, .. } => self.rewrite(base)?,
            CoreExpr::Let { bindings, body } => {
                for binding in bindings {
                    self.rewrite(&mut binding.value)?;
                }
                self.rewrite(body)?;
            }
            CoreExpr::If { clauses } => {
                for clause in clauses {
                    self.rewrite(&mut clause.condition)?;
                    self.rewrite(&mut clause.body)?;
                }
            }
            CoreExpr::Case { scrutinee, clauses } => {
                self.rewrite(scrutinee)?;
                for clause in clauses {
                    if let Some(guard) = &mut clause.guard {
                        self.rewrite(guard)?;
                    }
                    self.rewrite(&mut clause.body)?;
                }
            }
            CoreExpr::Lam { body, .. } => self.rewrite(body)?,
            CoreExpr::ConstructorChain { args, record, .. } => {
                for argument in args {
                    self.rewrite(argument)?;
                }
                self.rewrite(record)?;
            }
            CoreExpr::ListComprehension {
                expr,
                generators,
                guards,
                ..
            } => {
                self.rewrite(expr)?;
                for generator in generators {
                    self.rewrite(&mut generator.source)?;
                }
                for guard in guards {
                    self.rewrite(guard)?;
                }
            }
            CoreExpr::Try { .. }
            | CoreExpr::SqlQuery { .. }
            | CoreExpr::Int(_)
            | CoreExpr::Float(_)
            | CoreExpr::Binary(_)
            | CoreExpr::Atom(_)
            | CoreExpr::Var(_)
            | CoreExpr::RemoteFunRef { .. } => {}
        }
        Ok(())
    }

    fn context_clone(&mut self, identity: FunctionIdentity) -> Result<String, BoundaryError> {
        if let Some((_, active)) = self
            .active
            .iter()
            .rev()
            .find(|(active, _)| active == &identity)
        {
            return Ok(active.clone());
        }
        self.budget
            .reserve(
                super::specialization_budget::SpecializationKind::HigherOrder,
                &self.module,
                1,
            )
            .map_err(specialization_error)?;
        let ordinal = self.ordinal;
        self.ordinal = ordinal.saturating_add(1);
        let name = format!(
            "$aot_hof_context_{}_{}_{}",
            sanitize(&identity.0),
            identity.1,
            ordinal,
        );
        let mut function = self.helpers.get(&identity).cloned().ok_or_else(|| {
            specialization_error(format!(
                "error[native_ir.higher_order_context]: helper `{}/{}` is absent",
                identity.0, identity.1
            ))
        })?;
        function.name = name.clone();
        function.public = false;
        function.clear_method_dispatch();
        self.active.push((identity, name.clone()));
        self.rewrite_function(&mut function)?;
        self.active.pop();
        self.generated.push(function);
        Ok(name)
    }
}

fn has_callable_parameter(function: &CoreFunction) -> bool {
    function
        .params
        .iter()
        .any(|parameter| matches!(parameter.core_ty, Some(CoreType::Arrow { .. })))
}

fn sanitize(identity: &str) -> String {
    identity
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect()
}
