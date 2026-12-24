//! Give each region its own call boundary before suspension analysis.
//! The protected expression and its success clauses share one failure exit.
//! The handler runs outside that exit, and cleanup is outside both.

use super::super::generated_function::{parameter, Helper};
use crate::terlan_typeck::{
    CoreCaseClause, CoreExpr, CoreFunction, CoreLetBinding, CoreModule, CorePattern, CoreType,
};

const REGION: &str = "native-try-region";

pub(in crate::compiler::native_ir) fn is_region(function: &CoreFunction) -> bool {
    matches!(function.clauses.as_slice(), [clause] if clause.body.kind == REGION)
}

const STATUS: &str = "$caught_status";

pub(in crate::compiler::native_ir) fn prepare(core: &mut CoreModule) -> Result<(), String> {
    let mut generated = Vec::new();
    for function in &mut core.functions {
        let [clause] = function.clauses.as_slice() else {
            continue;
        };
        let Some(
            value @ CoreExpr::Try {
                body,
                of_clauses,
                catch_clauses,
                after_clause,
            },
        ) = &clause.body.core_expr
        else {
            continue;
        };
        // Literal and arithmetic regions remain entirely local. A direct
        // call can transitively park even if its own body has no yield.
        if !super::super::contains_process_yield(value) && !has_call(value) {
            continue;
        }
        if catch_clauses.is_empty()
            || of_clauses.len() > super::MAX_TRY_CLAUSES
            || catch_clauses.len() > super::MAX_TRY_CLAUSES
        {
            return Err("error[native_ir.try_clauses]: invalid protected clause count".into());
        }
        let protected = selected(*body.clone(), of_clauses);
        let caught = selected(CoreExpr::Var(STATUS.into()), catch_clauses);
        let body = helper(function, Region::Protected, protected, &mut generated)?;
        let handler = helper(function, Region::Handler, caught, &mut generated)?;
        let mut after = after_clause.clone();
        if let Some(cleanup) = &mut after {
            let expression = CoreExpr::Let {
                bindings: [&mut cleanup.trigger, &mut cleanup.body]
                    .into_iter()
                    .enumerate()
                    .map(|(index, expr)| CoreLetBinding {
                        pattern: CorePattern::Var(format!("$cleanup_{index}")),
                        value: std::mem::replace(expr.as_mut(), CoreExpr::Atom("Unit".into())),
                    })
                    .collect(),
                body: Box::new(CoreExpr::Atom("Unit".into())),
            };
            *cleanup.trigger = helper(function, Region::Cleanup, expression, &mut generated)?;
        }
        function.clauses[0].body.core_expr = Some(CoreExpr::Try {
            body: Box::new(body),
            of_clauses: vec![],
            catch_clauses: vec![CoreCaseClause {
                binding_success: false,
                pattern: CorePattern::Var(STATUS.into()),
                guard: None,
                body: handler,
            }],
            after_clause: after,
        });
    }
    core.functions.extend(generated);
    Ok(())
}

fn has_call(value: &CoreExpr) -> bool {
    let mut called = false;
    super::super::application::dynamic_targets::walk_expressions(value, &mut |expr| {
        called |= matches!(expr, CoreExpr::Call { .. } | CoreExpr::FunctionCall { .. });
    });
    called
}

fn selected(scrutinee: CoreExpr, clauses: &[CoreCaseClause]) -> CoreExpr {
    if clauses.is_empty() {
        scrutinee
    } else {
        CoreExpr::Case {
            scrutinee: Box::new(scrutinee),
            clauses: clauses.to_vec(),
        }
    }
}

enum Region {
    Protected,
    Handler,
    Cleanup,
}

fn helper(
    owner: &CoreFunction,
    region: Region,
    mut body: CoreExpr,
    output: &mut Vec<CoreFunction>,
) -> Result<CoreExpr, String> {
    super::super::case_lowering::lower_generated_cases(&mut body)?;
    let mut params = owner.params.clone();
    let role = match region {
        Region::Protected => "body",
        Region::Handler => {
            params.push(parameter(STATUS.into(), CoreType::FAILURE_STATUS.clone()));
            "handler"
        }
        Region::Cleanup => "cleanup",
    };
    let result = if matches!(region, Region::Cleanup) {
        CoreType::unit()
    } else {
        owner.core_return_type.clone().ok_or_else(|| {
            format!(
                "error[native_ir.try_region]: missing checked result for `{}/{}`",
                owner.name, owner.arity
            )
        })?
    };
    let helper = Helper {
        name: format!("$try_{role}_{}_{}", owner.name, owner.arity),
        source: owner.source.as_ref(),
        params,
        result,
        kind: REGION,
    };
    let call = helper.call();
    output.push(helper.build(body));
    Ok(call)
}
