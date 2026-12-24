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
        if !needs_region(value) {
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

/// A deferred call still needs a region for composition. Process transitions
/// by themselves require one only in the immediately evaluated scope.
fn needs_region(value: &CoreExpr) -> bool {
    use super::super::application_calls::{any_evaluated, any_expression};
    let mut call =
        |expr: &CoreExpr| matches!(expr, CoreExpr::Call { .. } | CoreExpr::FunctionCall { .. });
    any_evaluated(value, &mut |expr| match expr {
        CoreExpr::Lam { body, .. } => any_expression(body, &mut call),
        _ => call(expr) || super::super::is_process_transition(expr),
    })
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

#[test]
fn protected_regions_distinguish_deferred_yields_from_calls() {
    use crate::terlan_typeck::{
        CoreEffectSet, CoreIntrinsicCall, CoreIntrinsicId, CorePrimitiveIntrinsic,
    };
    let pause = CoreExpr::Intrinsic(CoreIntrinsicCall {
        id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessYield),
        args: Vec::new(),
        return_type: CoreType::Named("Unit".to_owned()),
        effects: CoreEffectSet {
            effects: vec!["vm.process".to_owned()],
        },
        span: crate::terlan_syntax::span::Span::new(0, 0),
    });
    let defer = |body| CoreExpr::Lam {
        params: vec![],
        parameter_types: vec![],
        body: Box::new(body),
    };
    let invoke = CoreExpr::FunctionCall {
        callee: Box::new(CoreExpr::Var("action".into())),
        args: vec![],
    };
    assert!(needs_region(&pause));
    assert!(!needs_region(&defer(pause.clone())));
    assert!(needs_region(&defer(defer(invoke))));
    assert!(needs_region(&CoreExpr::Tuple(vec![
        defer(pause.clone()),
        pause
    ])));
}
