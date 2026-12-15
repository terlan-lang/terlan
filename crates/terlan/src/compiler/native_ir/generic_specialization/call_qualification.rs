use super::*;

pub(super) fn qualify_local_calls(
    function: &mut CoreFunction,
    module: &str,
    local: &HashSet<(String, usize)>,
    constructors: &HashSet<String>,
) {
    let mut scoped = local.clone();
    scoped.retain(|(name, _)| !function.params.iter().any(|param| param.name == *name));
    for clause in &mut function.clauses {
        let mut local = scoped.clone();
        for pattern in clause.core_patterns.iter().flatten() {
            shadow_pattern(&mut local, pattern);
        }
        if let Some(guard) = clause
            .guard
            .as_mut()
            .and_then(|summary| summary.core_expr.as_mut())
        {
            qualify_expr_calls(guard, module, &local, constructors);
        }
        if let Some(body) = clause.body.core_expr.as_mut() {
            qualify_expr_calls(body, module, &local, constructors);
        }
    }
}

fn shadow_pattern(
    local: &mut HashSet<(String, usize)>,
    pattern: &crate::terlan_typeck::CorePattern,
) {
    let names = super::super::expression::pattern_bound_names(pattern);
    local.retain(|(name, _)| !names.contains(name));
}

fn qualify_expr_calls(
    expr: &mut CoreExpr,
    module: &str,
    local: &HashSet<(String, usize)>,
    constructors: &HashSet<String>,
) {
    match expr {
        CoreExpr::Var(name) => {
            if !name.contains('.') && local.iter().any(|(function, _)| function == name) {
                *name = format!("{module}.{name}");
            }
        }
        CoreExpr::Call { function, args, .. } => {
            for arg in args.iter_mut() {
                qualify_expr_calls(arg, module, local, constructors);
            }
            if !function.contains('.') && local.contains(&(function.clone(), args.len())) {
                *function = format!("{module}.{function}");
            }
        }
        CoreExpr::ConstructorCall {
            constructor,
            constructor_identity,
            args,
            ..
        } => {
            // Templates execute in their consumer's module after specialization.
            // Retain the checked provider identity for locally declared values.
            let identity = constructor_identity.as_deref().unwrap_or(constructor);
            if !identity.contains('.') && constructors.contains(identity) {
                *constructor_identity = Some(format!("{module}.{identity}"));
            }
            for arg in args {
                qualify_expr_calls(arg, module, local, constructors);
            }
        }
        CoreExpr::RemoteCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. }) => {
            for arg in args {
                qualify_expr_calls(arg, module, local, constructors);
            }
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. }
        | CoreExpr::FunctionCall {
            callee: receiver,
            args,
        } => {
            qualify_expr_calls(receiver, module, local, constructors);
            for arg in args {
                qualify_expr_calls(arg, module, local, constructors);
            }
        }
        CoreExpr::Tuple(items) | CoreExpr::List(items) | CoreExpr::Array(items) => {
            for item in items {
                qualify_expr_calls(item, module, local, constructors);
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
            qualify_expr_calls(head, module, local, constructors);
            qualify_expr_calls(tail, module, local, constructors);
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                qualify_expr_calls(&mut field.value, module, local, constructors);
            }
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                qualify_expr_calls(&mut field.value, module, local, constructors);
            }
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            qualify_expr_calls(base, module, local, constructors);
            for field in fields {
                qualify_expr_calls(&mut field.value, module, local, constructors);
            }
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::Cast { expr: base, .. }
        | CoreExpr::UnaryOp { operand: base, .. } => {
            qualify_expr_calls(base, module, local, constructors)
        }
        CoreExpr::Lam { params, body, .. } => {
            let mut scoped = local.clone();
            for pattern in params {
                shadow_pattern(&mut scoped, pattern);
            }
            qualify_expr_calls(body, module, &scoped, constructors);
        }
        CoreExpr::Let { bindings, body } => {
            let mut scoped = local.clone();
            for binding in bindings {
                qualify_expr_calls(&mut binding.value, module, &scoped, constructors);
                shadow_pattern(&mut scoped, &binding.pattern);
            }
            qualify_expr_calls(body, module, &scoped, constructors);
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                qualify_expr_calls(&mut clause.condition, module, local, constructors);
                qualify_expr_calls(&mut clause.body, module, local, constructors);
            }
        }
        CoreExpr::Case { scrutinee, clauses } => {
            qualify_expr_calls(scrutinee, module, local, constructors);
            for clause in clauses {
                let mut scoped = local.clone();
                shadow_pattern(&mut scoped, &clause.pattern);
                if let Some(guard) = &mut clause.guard {
                    qualify_expr_calls(guard, module, &scoped, constructors);
                }
                qualify_expr_calls(&mut clause.body, module, &scoped, constructors);
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            qualify_expr_calls(body, module, local, constructors);
            for clause in of_clauses.iter_mut().chain(catch_clauses) {
                let mut scoped = local.clone();
                shadow_pattern(&mut scoped, &clause.pattern);
                if let Some(guard) = &mut clause.guard {
                    qualify_expr_calls(guard, module, &scoped, constructors);
                }
                qualify_expr_calls(&mut clause.body, module, &scoped, constructors);
            }
            if let Some(after) = after_clause {
                qualify_expr_calls(&mut after.trigger, module, local, constructors);
                qualify_expr_calls(&mut after.body, module, local, constructors);
            }
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            let mut scoped = local.clone();
            for generator in generators {
                qualify_expr_calls(&mut generator.source, module, &scoped, constructors);
                shadow_pattern(&mut scoped, &generator.pattern);
            }
            for guard in guards {
                qualify_expr_calls(guard, module, &scoped, constructors);
            }
            qualify_expr_calls(expr, module, &scoped, constructors);
        }
        CoreExpr::SqlQuery { parameters, .. } => {
            for parameter in parameters {
                qualify_expr_calls(parameter, module, local, constructors);
            }
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            for arg in args {
                qualify_expr_calls(arg, module, local, constructors);
            }
            qualify_expr_calls(record, module, local, constructors);
        }
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
}
