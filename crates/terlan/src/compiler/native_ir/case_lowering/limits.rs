//! Bounded case-shape admission before recursive normalization.

use crate::terlan_typeck::CoreExpr;

/// Rejects malformed or deeply nested cases before the larger rewrite frame
/// can consume the compiler thread's stack.
pub(super) fn validate(
    expression: &CoreExpr,
    clause_limit: usize,
    depth_limit: usize,
) -> Result<(), String> {
    validate_at(
        expression,
        0,
        clause_limit,
        depth_limit,
        depth_limit.saturating_mul(2),
    )
}

fn validate_at(
    mut expression: &CoreExpr,
    depth: usize,
    clause_limit: usize,
    depth_limit: usize,
    mut remaining_cases: usize,
) -> Result<(), String> {
    // A grouped match has a linear success path. Walk it without adding
    // recursive frames. Bound the *total* extra steps per path because later
    // passes still consume the nested Core representation.
    let mut in_chain = false;
    while let Some((scrutinee, success, exits)) = super::binding_steps::step(expression) {
        in_chain = true;
        check_shape(exits.len() + 1, depth, clause_limit, depth_limit)?;
        remaining_cases = consume_case(remaining_cases)?;
        let nested =
            |child| validate_at(child, depth + 1, clause_limit, depth_limit, remaining_cases);
        nested(scrutinee)?;
        if let Some(guard) = &success.guard {
            nested(guard)?;
        }
        for exit in exits {
            if let Some(guard) = &exit.guard {
                nested(guard)?;
            }
            nested(&exit.body)?;
        }
        expression = &success.body;
    }
    let depth = depth + usize::from(in_chain);
    let validate_child =
        |child: &CoreExpr| validate_at(child, depth, clause_limit, depth_limit, remaining_cases);
    match expression {
        CoreExpr::Case { scrutinee, clauses } => {
            check_shape(clauses.len(), depth, clause_limit, depth_limit)?;
            let remaining_cases = consume_case(remaining_cases)?;
            let nested =
                |child| validate_at(child, depth + 1, clause_limit, depth_limit, remaining_cases);
            nested(scrutinee)?;
            for clause in clauses {
                if let Some(guard) = &clause.guard {
                    nested(guard)?;
                }
                nested(&clause.body)?;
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

fn check_shape(
    count: usize,
    depth: usize,
    clause_limit: usize,
    depth_limit: usize,
) -> Result<(), String> {
    if count == 0 {
        return Err("error[native_ir.case_empty]: scalar case has no clauses".to_string());
    }
    if count > clause_limit {
        return Err(format!("error[native_ir.case_clause_limit]: scalar case has {count} clauses; maximum is {clause_limit}"));
    }
    if depth >= depth_limit {
        return Err(format!("error[native_ir.case_depth_limit]: scalar case nesting exceeds {depth_limit} expressions"));
    }
    Ok(())
}

fn consume_case(remaining: usize) -> Result<usize, String> {
    remaining.checked_sub(1).ok_or_else(|| {
        "error[native_ir.case_depth_limit]: combined case and binding depth exceeds native traversal limit".to_string()
    })
}
