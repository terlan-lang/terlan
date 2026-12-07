//! Bounded case-shape admission before recursive normalization.

use crate::terlan_typeck::CoreExpr;

/// Rejects malformed or deeply nested cases before the larger rewrite frame
/// can consume the compiler thread's stack.
pub(super) fn validate(
    expression: &CoreExpr,
    clause_limit: usize,
    depth_limit: usize,
) -> Result<(), String> {
    validate_at(expression, 0, clause_limit, depth_limit)
}

fn validate_at(
    expression: &CoreExpr,
    depth: usize,
    clause_limit: usize,
    depth_limit: usize,
) -> Result<(), String> {
    let validate_child = |child: &CoreExpr| validate_at(child, depth, clause_limit, depth_limit);
    match expression {
        CoreExpr::Case { scrutinee, clauses } => {
            if clauses.is_empty() {
                return Err("error[native_ir.case_empty]: scalar case has no clauses".to_string());
            }
            if clauses.len() > clause_limit {
                return Err(format!(
                    "error[native_ir.case_clause_limit]: scalar case has {} clauses; maximum is {clause_limit}",
                    clauses.len(),
                ));
            }
            if depth >= depth_limit {
                return Err(format!(
                    "error[native_ir.case_depth_limit]: scalar case nesting exceeds {depth_limit} expressions"
                ));
            }
            let nested_depth = depth.saturating_add(1);
            validate_at(scrutinee, nested_depth, clause_limit, depth_limit)?;
            for clause in clauses {
                if let Some(guard) = &clause.guard {
                    validate_at(guard, nested_depth, clause_limit, depth_limit)?;
                }
                validate_at(&clause.body, nested_depth, clause_limit, depth_limit)?;
            }
        }
        CoreExpr::Call { args, .. }
        | CoreExpr::RemoteCall { args, .. }
        | CoreExpr::ConstructorCall { args, .. }
        | CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall { args, .. })
        | CoreExpr::Tuple(args)
        | CoreExpr::List(args)
        | CoreExpr::Array(args) => {
            for argument in args {
                validate_child(argument)?;
            }
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. }
        | CoreExpr::FunctionCall {
            callee: receiver,
            args,
        } => {
            validate_child(receiver)?;
            for argument in args {
                validate_child(argument)?;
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
            validate_child(head)?;
            validate_child(tail)?;
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                validate_child(&field.value)?;
            }
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                validate_child(&field.value)?;
            }
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            validate_child(base)?;
            for field in fields {
                validate_child(&field.value)?;
            }
        }
        CoreExpr::FieldAccess { base, .. }
        | CoreExpr::RecordAccess { base, .. }
        | CoreExpr::Cast { expr: base, .. }
        | CoreExpr::UnaryOp { operand: base, .. }
        | CoreExpr::Lam { body: base, .. } => validate_child(base)?,
        CoreExpr::Let { bindings, body } => {
            for binding in bindings {
                validate_child(&binding.value)?;
            }
            validate_child(body)?;
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                validate_child(&clause.condition)?;
                validate_child(&clause.body)?;
            }
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            for argument in args {
                validate_child(argument)?;
            }
            validate_child(record)?;
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            validate_child(expr)?;
            for generator in generators {
                validate_child(&generator.source)?;
            }
            for guard in guards {
                validate_child(guard)?;
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            validate_child(body)?;
            for clause in of_clauses.iter().chain(catch_clauses) {
                if let Some(guard) = &clause.guard {
                    validate_child(guard)?;
                }
                validate_child(&clause.body)?;
            }
            if let Some(after) = after_clause {
                validate_child(&after.trigger)?;
                validate_child(&after.body)?;
            }
        }
        CoreExpr::SqlQuery { parameters, .. } => {
            for parameter in parameters {
                validate_child(parameter)?;
            }
        }
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
    Ok(())
}
