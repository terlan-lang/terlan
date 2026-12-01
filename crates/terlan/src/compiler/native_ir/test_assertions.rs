//! Native test adapters retain assertion operands from the original evaluation.

use crate::terlan_typeck::{
    CoreEffectSet, CoreExpr, CoreIfClause, CoreIntrinsicCall, CoreIntrinsicId, CoreLetBinding,
    CoreModule, CorePattern, CoreTupleTypeElem, CoreType,
};

use super::{effect_values::ERASED_VALUE_TYPE, NativeIrResult};

pub(crate) fn test_assertion_entry(name: &str) -> String {
    format!("$test_assertions_{name}")
}

/// Keeps ordinary Bool functions intact and adds private compiler-owned test entries.
pub(crate) fn instrument_test_assertions(
    cores: &mut [CoreModule],
    roots: &[(String, String, usize)],
) -> NativeIrResult<Vec<(String, String, usize)>> {
    super::resolve_selected_imports(cores)?;
    let mut entries = Vec::with_capacity(roots.len());
    for (module, name, arity) in roots {
        let core = cores
            .iter_mut()
            .find(|core| core.module == *module)
            .ok_or("test assertion adapter cannot find its module")?;
        let original = core
            .functions
            .iter()
            .find(|function| function.name == *name && function.arity == *arity)
            .ok_or("test assertion adapter cannot find its function")?;
        let mut adapter = original.clone();
        adapter.source = Some(original.source_declaration(module));
        let mut reporter = Reporter::default();
        for clause in &mut adapter.clauses {
            if let Some(body) = clause.body.core_expr.take() {
                clause.body.core_expr = Some(reporter.report(body));
            }
        }
        if reporter.assertions == 0 {
            entries.push((module.clone(), name.clone(), *arity));
            continue;
        }
        adapter.name = test_assertion_entry(name);
        adapter.public = true;
        adapter.core_return_type = Some(erased());
        adapter.return_type = erased().contract_text();
        entries.push((module.clone(), adapter.name.clone(), *arity));
        core.functions.push(adapter);
    }
    Ok(entries)
}

#[derive(Default)]
struct Reporter {
    next: usize,
    assertions: usize,
}

impl Reporter {
    fn local(&mut self, label: &str) -> String {
        let name = format!("$assert_{label}_{}", self.next);
        self.next += 1;
        name
    }

    fn report(&mut self, expr: CoreExpr) -> CoreExpr {
        if let Some((kind, expected, found)) = comparison(&expr) {
            return self.compare(kind, expected, found);
        }
        match expr {
            CoreExpr::UnaryOp { operator, operand } if operator == "not" => {
                if let Some((kind, expected, found)) = comparison(&operand) {
                    self.compare(!kind, expected, found)
                } else {
                    boxed(CoreExpr::UnaryOp { operator, operand })
                }
            }
            CoreExpr::BinaryOp {
                operator,
                left,
                right,
            } if operator == "and" || operator == "or" => {
                let left = self.report(*left);
                let right = self.report(*right);
                self.combine(left, right, operator == "and")
            }
            CoreExpr::Let { bindings, body } => {
                let mut result = self.report(*body);
                for binding in bindings.into_iter().rev() {
                    let discarded = matches!(&binding.pattern, CorePattern::Var(name) if name.starts_with("$seq"));
                    if discarded && comparison(&binding.value).is_some() {
                        let assertion = self.report(binding.value);
                        result = self.combine(assertion, result, true);
                    } else {
                        result = CoreExpr::Let {
                            bindings: vec![binding],
                            body: Box::new(result),
                        };
                    }
                }
                result
            }
            CoreExpr::If { mut clauses } => {
                for clause in &mut clauses {
                    clause.body = self.report(std::mem::replace(&mut clause.body, atom(false)));
                }
                CoreExpr::If { clauses }
            }
            CoreExpr::Case {
                scrutinee,
                mut clauses,
            } => {
                for clause in &mut clauses {
                    clause.body = self.report(std::mem::replace(&mut clause.body, atom(false)));
                }
                CoreExpr::Case { scrutinee, clauses }
            }
            CoreExpr::Try {
                body,
                mut of_clauses,
                mut catch_clauses,
                after_clause,
            } => {
                let body = if of_clauses.is_empty() {
                    Box::new(self.report(*body))
                } else {
                    body
                };
                for clause in of_clauses.iter_mut().chain(&mut catch_clauses) {
                    clause.body = self.report(std::mem::replace(&mut clause.body, atom(false)));
                }
                CoreExpr::Try {
                    body,
                    of_clauses,
                    catch_clauses,
                    after_clause,
                }
            }
            other => boxed(other),
        }
    }

    fn compare(&mut self, equal: bool, expected: CoreExpr, found: CoreExpr) -> CoreExpr {
        self.assertions += 1;
        if !can_capture_operands(&expected, &found) {
            return boxed(CoreExpr::BinaryOp {
                operator: if equal { "==" } else { "!=" }.into(),
                left: Box::new(expected),
                right: Box::new(found),
            });
        }
        let expected_name = self.local("expected");
        let found_name = self.local("found");
        let kind = if equal {
            "test_assert_equal"
        } else {
            "test_assert_not_equal"
        };
        CoreExpr::Let {
            bindings: vec![
                binding(&expected_name, expected),
                binding(&found_name, found),
            ],
            body: Box::new(CoreExpr::If {
                clauses: vec![
                    CoreIfClause {
                        condition: CoreExpr::BinaryOp {
                            operator: if equal { "==" } else { "!=" }.into(),
                            left: Box::new(var(&expected_name)),
                            right: Box::new(var(&found_name)),
                        },
                        body: boxed(atom(true)),
                    },
                    CoreIfClause {
                        condition: atom(true),
                        body: boxed(CoreExpr::Cast {
                            expr: Box::new(CoreExpr::Tuple(vec![
                                CoreExpr::Atom(kind.into()),
                                boxed(var(&expected_name)),
                                boxed(var(&found_name)),
                            ])),
                            target_type: CoreType::Tuple(vec![
                                CoreTupleTypeElem::Type(CoreType::Atom),
                                CoreTupleTypeElem::Type(erased()),
                                CoreTupleTypeElem::Type(erased()),
                            ]),
                        }),
                    },
                ],
            }),
        }
    }

    fn combine(&mut self, left: CoreExpr, right: CoreExpr, conjunction: bool) -> CoreExpr {
        let result = self.local("result");
        let passed = CoreExpr::BinaryOp {
            operator: "and".into(),
            left: Box::new(CoreExpr::Intrinsic(CoreIntrinsicCall {
                id: CoreIntrinsicId::ErasedValueIs(CoreType::Bool),
                args: vec![var(&result)],
                return_type: CoreType::Bool,
                effects: CoreEffectSet {
                    effects: vec!["pure".into()],
                },
                span: crate::terlan_syntax::span::Span::new(0, 0),
            })),
            right: Box::new(CoreExpr::Cast {
                expr: Box::new(var(&result)),
                target_type: CoreType::Bool,
            }),
        };
        let (on_true, on_false) = if conjunction {
            (right, var(&result))
        } else {
            (var(&result), right)
        };
        CoreExpr::Let {
            bindings: vec![binding(&result, left)],
            body: Box::new(CoreExpr::If {
                clauses: vec![
                    CoreIfClause {
                        condition: passed,
                        body: on_true,
                    },
                    CoreIfClause {
                        condition: atom(true),
                        body: on_false,
                    },
                ],
            }),
        }
    }
}

/// Captures only operands whose physical identity remains obvious after binding.
/// Complex calls keep their original checked comparison because independently
/// inferring two synthetic locals can split aliases or context-driven results.
fn can_capture_operands(expected: &CoreExpr, found: &CoreExpr) -> bool {
    matches!(expected, CoreExpr::Int(_) | CoreExpr::Float(_))
        || matches!(
            (expected, found),
            (CoreExpr::Binary(_), CoreExpr::Binary(_))
                | (CoreExpr::List(_), CoreExpr::List(_))
                | (CoreExpr::Tuple(_), CoreExpr::Tuple(_))
                | (CoreExpr::Map(_), CoreExpr::Map(_))
        )
}

/// True denotes equality; false denotes a value that must differ.
fn comparison(expr: &CoreExpr) -> Option<(bool, CoreExpr, CoreExpr)> {
    let (function, args) = match expr {
        CoreExpr::Call { function, args, .. } => (function.strip_prefix("std.test.Test.")?, args),
        CoreExpr::RemoteCall {
            module,
            function,
            args,
            ..
        } if module == "std.test.Test" => (function.as_str(), args),
        _ => return None,
    };
    match (function, args.as_slice()) {
        ("assert_equal", [expected, found]) => Some((true, expected.clone(), found.clone())),
        ("assert_not_equal", [expected, found]) => Some((false, expected.clone(), found.clone())),
        ("assert" | "assert_true", [found]) => Some((true, atom(true), found.clone())),
        ("assert_false", [found]) => Some((true, atom(false), found.clone())),
        ("fail", []) => Some((true, atom(true), atom(false))),
        _ => None,
    }
}

fn erased() -> CoreType {
    CoreType::Named(ERASED_VALUE_TYPE.into())
}
fn boxed(expr: CoreExpr) -> CoreExpr {
    CoreExpr::Cast {
        expr: Box::new(expr),
        target_type: erased(),
    }
}
fn atom(value: bool) -> CoreExpr {
    CoreExpr::Atom(value.to_string())
}
fn var(name: &str) -> CoreExpr {
    CoreExpr::Var(name.into())
}
fn binding(name: &str, value: CoreExpr) -> CoreLetBinding {
    CoreLetBinding {
        pattern: CorePattern::Var(name.into()),
        value,
    }
}
