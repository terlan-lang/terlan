//! Lexical parameter origins and integer bounds valid at a recursive edge.

use super::super::{CoreFunctionClause, CorePattern};
use super::{CoreDecreaseKind, CoreExpr, CoreFunction, CoreProductivityBoundary};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
pub(super) struct Origin {
    parameter: usize,
    relation: CoreDecreaseKind,
}

#[derive(Clone, Default)]
pub(super) struct AnalysisEnvironment {
    origins: BTreeMap<String, Origin>,
    lower_bounded: BTreeSet<usize>,
    pub(super) boundaries: BTreeSet<CoreProductivityBoundary>,
}

impl AnalysisEnvironment {
    pub(super) fn for_clause(function: &CoreFunction, clause: &CoreFunctionClause) -> Self {
        let mut environment = Self::default();
        for (index, param) in function.params.iter().enumerate() {
            environment.origins.insert(
                param.name.clone(),
                Origin {
                    parameter: index,
                    relation: CoreDecreaseKind::NonIncreasing,
                },
            );
        }
        for (index, pattern) in clause.core_patterns.iter().enumerate() {
            if let Some(pattern) = pattern {
                environment.bind(
                    pattern,
                    Some(Origin {
                        parameter: index,
                        relation: CoreDecreaseKind::NonIncreasing,
                    }),
                );
            }
        }
        environment
    }

    pub(super) fn origin(&self, expr: &CoreExpr) -> Option<Origin> {
        match expr {
            CoreExpr::Var(name) => self.origins.get(name).copied(),
            _ => None,
        }
    }

    pub(super) fn bind(&mut self, pattern: &CorePattern, source: Option<Origin>) {
        use super::super::patterns::BindingProjection;
        pattern.visit_bindings(|name, projection| {
            let origin = match projection {
                BindingProjection::Whole => source,
                BindingProjection::Subterm => source.map(|origin| Origin {
                    parameter: origin.parameter,
                    relation: CoreDecreaseKind::Structural,
                }),
                BindingProjection::Capture => None,
            };
            if let Some(origin) = origin {
                self.origins.insert(name.to_owned(), origin);
            } else {
                // A new binding always shadows the old one, even if its value
                // has no provable relation to the original parameter.
                self.origins.remove(name);
            }
        });
    }
}

pub(super) fn add_integer_constraints(
    expr: &CoreExpr,
    truth: bool,
    environment: &mut AnalysisEnvironment,
) {
    let CoreExpr::BinaryOp {
        operator,
        left,
        right,
    } = expr
    else {
        return;
    };
    if (truth && operator == "and") || (!truth && operator == "or") {
        add_integer_constraints(left, truth, environment);
        add_integer_constraints(right, truth, environment);
        return;
    }
    let lower_bounded_name = match (truth, operator.as_str(), left.as_ref(), right.as_ref()) {
        (true, ">" | ">=", CoreExpr::Var(name), CoreExpr::Int(_))
        | (false, "<" | "<=", CoreExpr::Var(name), CoreExpr::Int(_))
        | (true, "<" | "<=", CoreExpr::Int(_), CoreExpr::Var(name))
        | (false, ">" | ">=", CoreExpr::Int(_), CoreExpr::Var(name)) => name,
        _ => return,
    };
    if let Some(Origin {
        parameter,
        relation: CoreDecreaseKind::NonIncreasing,
    }) = environment.origins.get(lower_bounded_name)
    {
        environment.lower_bounded.insert(*parameter);
    }
}

pub(super) fn argument_relation(
    caller: &CoreFunction,
    expr: &CoreExpr,
    target_parameter: usize,
    environment: &AnalysisEnvironment,
    domains: &super::domains::IntegerDomains<'_>,
) -> CoreDecreaseKind {
    if let CoreExpr::Var(name) = expr {
        return environment
            .origins
            .get(name)
            .filter(|origin| origin.parameter == target_parameter)
            .map_or(CoreDecreaseKind::Unknown, |origin| origin.relation);
    }
    let CoreExpr::BinaryOp {
        operator,
        left,
        right,
    } = expr
    else {
        return CoreDecreaseKind::Unknown;
    };
    let name = match (operator.as_str(), left.as_ref(), right.as_ref()) {
        ("-", CoreExpr::Var(name), CoreExpr::Int(amount)) if *amount > 0 => name,
        ("+", CoreExpr::Var(name), CoreExpr::Int(amount)) if *amount < 0 => name,
        _ => return CoreDecreaseKind::Unknown,
    };
    let Some(origin) = environment.origins.get(name) else {
        return CoreDecreaseKind::Unknown;
    };
    // A lower bound and an integer step do not imply strict descent on
    // Float or Number. At 2^54, subtracting one can leave a float unchanged.
    if origin.parameter == target_parameter
        && origin.relation == CoreDecreaseKind::NonIncreasing
        && environment.lower_bounded.contains(&origin.parameter)
        && domains.is_integer_parameter(caller, origin.parameter)
    {
        CoreDecreaseKind::GuardedInteger
    } else {
        CoreDecreaseKind::Unknown
    }
}
