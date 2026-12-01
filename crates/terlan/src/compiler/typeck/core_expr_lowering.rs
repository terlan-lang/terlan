use super::core_intrinsic_lowering::core_intrinsic_call_expr_from_syntax;
use super::core_pattern_lowering::{core_pattern_from_syntax, core_patterns_from_syntax_slice};
use super::core_sql_lowering::sql_query_core_expr_from_syntax;
use super::*;

#[path = "core_expr_lowering/calls.rs"]
mod calls;
use calls::{
    core_constructor_chain_expr_from_syntax, core_function_call_expr_from_syntax,
    core_named_call_expr_from_syntax, core_remote_call_expr_from_syntax,
};

#[path = "core_expr_lowering/name_case.rs"]
mod name_case;
use name_case::{starts_with_ascii_lowercase, starts_with_ascii_uppercase};
#[path = "core_expr_lowering/lambda.rs"]
mod lambda;

/// Converts a syntax-output expression into a typed Core expression when covered.
///
/// Inputs:
/// - `expr`: syntax-output expression summary produced by the parser pipeline.
///
/// Output:
/// - `Some(CoreExpr)` for the first typed Core expression subset.
/// - `None` for forms that still require richer Core identity, typing, or
///   control-flow payloads.
///
/// Transformation:
/// - Reconstructs typed Core expression nodes from syntax-output kind, text,
///   and child expressions, without backend lowering or rendered summary text.
pub(crate) fn core_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    match expr.kind {
        SyntaxExprKind::Int => expr
            .text
            .as_ref()
            .and_then(|value| value.parse::<i64>().ok())
            .map(CoreExpr::Int),
        SyntaxExprKind::Float => expr.text.clone().map(CoreExpr::Float),
        SyntaxExprKind::Binary => expr.text.clone().map(CoreExpr::Binary),
        SyntaxExprKind::Atom => expr.text.clone().map(CoreExpr::Atom),
        SyntaxExprKind::Var => expr.text.clone().map(CoreExpr::Var),
        SyntaxExprKind::Tuple => core_exprs_from_syntax_children(expr).map(CoreExpr::Tuple),
        SyntaxExprKind::List => core_exprs_from_syntax_children(expr).map(CoreExpr::List),
        SyntaxExprKind::ListCons => core_list_cons_expr_from_syntax(expr),
        SyntaxExprKind::Array => core_exprs_from_syntax_children(expr).map(CoreExpr::Array),
        SyntaxExprKind::Index => core_index_expr_from_syntax(expr),
        SyntaxExprKind::IndexAssign => core_index_assign_expr_from_syntax(expr),
        SyntaxExprKind::ListComprehension => core_list_comprehension_expr_from_syntax(expr),
        SyntaxExprKind::Let => core_let_expr_from_syntax(expr),
        SyntaxExprKind::Sequence => core_sequence_expr_from_syntax(expr),
        SyntaxExprKind::Map => core_map_expr_fields_from_syntax(expr).map(CoreExpr::Map),
        SyntaxExprKind::BinaryLayout => core_binary_layout_expr_from_syntax(expr),
        SyntaxExprKind::RecordConstruct => core_record_construct_expr_from_syntax(expr),
        SyntaxExprKind::FieldAccess => core_field_access_expr_from_syntax(expr),
        SyntaxExprKind::RecordAccess => core_record_access_expr_from_syntax(expr),
        SyntaxExprKind::RecordUpdate => core_record_update_expr_from_syntax(expr),
        SyntaxExprKind::TemplateInstantiate => core_template_instantiate_expr_from_syntax(expr),
        SyntaxExprKind::ConstructorChain => core_constructor_chain_expr_from_syntax(expr),
        SyntaxExprKind::RemoteFunRef => core_remote_fun_ref_expr_from_syntax(expr),
        SyntaxExprKind::Cast => {
            core_host_array_argument(expr).or_else(|| core_cast_expr_from_syntax(expr))
        }
        SyntaxExprKind::UnaryOp => core_unary_op_expr_from_syntax(expr),
        SyntaxExprKind::Call if expr.remote.is_some() => core_checked_receiver_call(expr)
            .or_else(|| core_intrinsic_call_expr_from_syntax(expr))
            .or_else(|| core_remote_call_expr_from_syntax(expr)),
        SyntaxExprKind::Call if expr.remote.is_none() => core_checked_receiver_call(expr)
            .or_else(|| core_syntax_mutable_receiver_call_expr_from_syntax(expr))
            .or_else(|| core_intrinsic_call_expr_from_syntax(expr))
            .or_else(|| core_syntax_receiver_call_expr_from_syntax(expr))
            .or_else(|| core_named_call_expr_from_syntax(expr)),
        SyntaxExprKind::FunctionCall => core_function_call_expr_from_syntax(expr),
        SyntaxExprKind::Case if expr.children.len() == 1 => {
            let scrutinee = Box::new(core_expr_from_syntax(&expr.children[0])?);
            let mut clauses = core_case_clauses_from_syntax(expr)?;
            // A checked one-clause tuple case is an irrefutable product
            // destructuring. Preserve it as the internal binding form so
            // scalar replacement keeps working after pattern syntax was
            // removed from source-level `let`.
            if clauses.len() == 1
                && clauses[0].guard.is_none()
                && matches!(clauses[0].pattern, CorePattern::Tuple(_))
            {
                let clause = clauses.pop()?;
                return Some(CoreExpr::Let {
                    bindings: vec![CoreLetBinding {
                        pattern: clause.pattern,
                        value: *scrutinee,
                    }],
                    body: Box::new(clause.body),
                });
            }
            Some(CoreExpr::Case { scrutinee, clauses })
        }
        SyntaxExprKind::Try => core_try_expr_from_syntax(expr),
        SyntaxExprKind::If => core_if_expr_from_syntax(expr),
        SyntaxExprKind::RawMacro => sql_query_core_expr_from_syntax(expr),
        SyntaxExprKind::Fun if expr.clauses.len() == 1 => lambda::lower(expr),
        SyntaxExprKind::BinaryOp => {
            let operator = expr.operator.clone()?;
            if matches!(operator.as_str(), "and" | "or") {
                return core_logical_expr_from_syntax(expr, &operator);
            }
            let left = expr.children.first().and_then(core_expr_from_syntax)?;
            let right = expr.children.get(1).and_then(core_expr_from_syntax)?;
            if operator == ".." {
                return Some(CoreExpr::Call {
                    type_args: Vec::new(),
                    function: "std.range.Range.inclusive".to_string(),
                    args: vec![left, right],
                });
            }
            if operator == "in" {
                return Some(CoreExpr::Call {
                    type_args: Vec::new(),
                    function: "std.range.Range.contains".to_string(),
                    args: vec![right, left],
                });
            }
            Some(CoreExpr::BinaryOp {
                operator,
                left: Box::new(left),
                right: Box::new(right),
            })
        }
        SyntaxExprKind::Fun
        | SyntaxExprKind::Call
        | SyntaxExprKind::Case
        | SyntaxExprKind::Macro
        | SyntaxExprKind::HtmlBlock
        | SyntaxExprKind::Quote
        | SyntaxExprKind::Unquote => None,
    }
}

fn core_host_array_argument(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    use super::checked_receiver_calls::HostArrayConversion;

    let id = expr
        .raw
        .as_deref()?
        .strip_prefix("$js_array_argument:")?
        .parse()
        .ok()?;
    let adaptation = super::checked_receiver_calls::lowered_host_array(id)?;
    let mut value = core_expr_from_syntax(expr.children.first()?)?;
    if let Some(conversion) = adaptation.conversion {
        let (operation, parameter_types, args, return_type) = match conversion {
            HostArrayConversion::FromList { input, output } => (
                "std.js.Array.from_list".into(),
                vec![input],
                vec![value],
                output,
            ),
            HostArrayConversion::TuplePack {
                operation,
                parameters,
                output,
            } => {
                let CoreExpr::List(mut items) = value else {
                    return None;
                };
                let tail = items.pop()?;
                (
                    operation,
                    parameters,
                    vec![CoreExpr::List(items), tail],
                    output,
                )
            }
        };
        value = CoreExpr::Intrinsic(CoreIntrinsicCall {
            id: CoreIntrinsicId::NativeOperation {
                operation,
                parameter_types,
            },
            args,
            return_type,
            effects: CoreEffectSet {
                effects: vec!["js-host".into()],
            },
            span: expr.span.into(),
        });
    }
    for _ in 0..adaptation.option_layers {
        value = CoreExpr::Tuple(vec![CoreExpr::Atom("some".into()), value]);
    }
    Some(value)
}

/// Lowers one associative logical chain into a balanced CoreIR tree.
///
/// Flattening uses an explicit work list so source files with long validation
/// predicates do not consume the Rust call stack. Pairwise reconstruction
/// retains operand order and bounds subsequent CoreIR traversal depth to the
/// logarithm of the operand count.
fn core_logical_expr_from_syntax(expr: &SyntaxExprOutput, operator: &str) -> Option<CoreExpr> {
    let conjunction = operator == "and";
    let same_operator = |candidate: Option<&str>| {
        candidate.is_some_and(|candidate| {
            (candidate == "and") == conjunction && matches!(candidate, "and" | "or")
        })
    };
    let mut pending = vec![expr];
    let mut operands = Vec::new();
    while let Some(candidate) = pending.pop() {
        if candidate.kind == SyntaxExprKind::BinaryOp
            && same_operator(candidate.operator.as_deref())
            && candidate.children.len() == 2
        {
            pending.push(&candidate.children[1]);
            pending.push(&candidate.children[0]);
        } else {
            operands.push(core_expr_from_syntax(candidate)?);
        }
    }

    while operands.len() > 1 {
        let mut combined = Vec::with_capacity(operands.len().div_ceil(2));
        let mut pairs = operands.into_iter();
        while let Some(left) = pairs.next() {
            if let Some(right) = pairs.next() {
                combined.push(CoreExpr::BinaryOp {
                    operator: operator.to_string(),
                    left: Box::new(left),
                    right: Box::new(right),
                });
            } else {
                combined.push(left);
            }
        }
        operands = combined;
    }
    operands.pop()
}

/// Converts a syntax-output sequence into a CoreIR let chain.
///
/// Inputs:
/// - `expr`: syntax-output sequence expression.
///
/// Output:
/// - `Some(CoreExpr)` that evaluates every sequence item in order and returns
///   the final item's value.
///
/// Transformation:
/// - Models sequence items before the final expression as discard bindings.
///   This gives the evaluator a single existing CoreIR form for ordered
///   execution without adding a second sequencing node.
fn core_sequence_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::Sequence) {
        return None;
    }
    let (last, prefix) = expr.children.split_last()?;
    if prefix.is_empty() {
        return core_expr_from_syntax(last);
    }
    let bindings = prefix
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let value = core_expr_from_syntax(item)?;
            let pattern = match &value {
                CoreExpr::MutableReceiverCall { receiver, .. } => match receiver.as_ref() {
                    CoreExpr::Var(name) => CorePattern::Var(name.clone()),
                    _ => CorePattern::Var(format!("$seq{index}")),
                },
                _ => CorePattern::Var(format!("$seq{index}")),
            };
            Some(CoreLetBinding { pattern, value })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(CoreExpr::Let {
        bindings,
        body: Box::new(core_expr_from_syntax(last)?),
    })
}

fn core_checked_receiver_call(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    use super::checked_receiver_calls::{selected, CapturedReceiverCall};
    let (callee, arguments) = expr.children.split_first()?;
    let captured = selected(expr)?;
    let (checked, argument_order) = match captured {
        CapturedReceiverCall::Adapter(checked) => (checked, Vec::new()),
        CapturedReceiverCall::Overload(checked, order) => (checked, order),
        CapturedReceiverCall::Indexed(mut call) => {
            let (receiver, key) = if callee.kind == SyntaxExprKind::FieldAccess {
                let [key] = arguments else {
                    return None;
                };
                (callee.children.first()?, key)
            } else {
                let [receiver, key] = arguments else {
                    return None;
                };
                (receiver, key)
            };
            call.args = vec![
                core_expr_from_syntax(receiver)?,
                core_expr_from_syntax(key)?,
            ];
            return Some(CoreExpr::Intrinsic(call));
        }
    };
    let receiver = core_expr_from_syntax(callee.children.first()?)?;
    let consumed = checked
        .fixed_keys
        .map_or(0, |operation| operation.consumed());
    let (keys, arguments) = arguments.split_at_checked(consumed)?;
    let mut args = vec![receiver];
    args.extend(
        arguments
            .iter()
            .map(core_expr_from_syntax)
            .collect::<Option<Vec<_>>>()?,
    );
    for (index, target_type) in checked.argument_casts {
        let argument = args.get_mut(index + 1)?;
        let value = std::mem::replace(argument, CoreExpr::Atom("unit".into()));
        *argument = CoreExpr::Cast {
            expr: Box::new(value),
            target_type,
        };
    }
    for (index, expected) in checked.callback_parameters {
        let Some(CoreExpr::Lam {
            params,
            parameter_types,
            ..
        }) = args.get_mut(index + 1)
        else {
            continue;
        };
        if params.len() == expected.len() {
            parameter_types.resize_with(params.len(), || None);
            for (annotation, ty) in parameter_types.iter_mut().zip(expected) {
                if annotation.is_none() {
                    *annotation = ty;
                }
            }
        }
    }
    let mut bindings = keys
        .iter()
        .enumerate()
        .filter(|(_, key)| key.kind != SyntaxExprKind::Binary)
        .map(|(index, key)| {
            Some(CoreLetBinding {
                pattern: CorePattern::Var(format!("$receiver_key_{}_{index}", expr.span.start)),
                value: core_expr_from_syntax(key)?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    if !bindings.is_empty() {
        // Evaluate the receiver before evaluating the proved singleton keys.
        let name = format!("$receiver_{}", expr.span.start);
        let value = std::mem::replace(&mut args[0], CoreExpr::Var(name.clone()));
        bindings.insert(
            0,
            CoreLetBinding {
                pattern: CorePattern::Var(name),
                value,
            },
        );
    }
    if !argument_order.is_empty() && argument_order.iter().copied().ne(0..args.len()) {
        // A named call still evaluates its receiver and arguments in source order.
        let names = args
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                let name = format!("$receiver_argument_{}_{index}", expr.span.start);
                bindings.push(CoreLetBinding {
                    pattern: CorePattern::Var(name.clone()),
                    value,
                });
                name
            })
            .collect::<Vec<_>>();
        args = argument_order
            .into_iter()
            .map(|index| names.get(index).cloned().map(CoreExpr::Var))
            .collect::<Option<Vec<_>>>()?;
    }
    let call = CoreExpr::RemoteCall {
        type_args: checked.type_arguments,
        module: checked.module,
        function: checked.function,
        args,
    };
    Some(if bindings.is_empty() {
        call
    } else {
        CoreExpr::Let {
            bindings,
            body: Box::new(call),
        }
    })
}

/// Converts known collection mutator receiver calls into CoreIR mutation calls.
fn core_syntax_mutable_receiver_call_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::Call) || expr.remote.is_some() {
        return None;
    }
    let (callee, args) = expr.children.split_first()?;
    if !matches!(callee.kind, SyntaxExprKind::FieldAccess) {
        return None;
    }
    let method = callee.text.as_deref()?;
    if !core_syntax_mutable_receiver_method(method) || !expr.type_args.is_empty() {
        return None;
    }
    let receiver = callee.children.first()?;
    Some(CoreExpr::MutableReceiverCall {
        receiver: Box::new(core_expr_from_syntax(receiver)?),
        method: method.to_string(),
        args: args
            .iter()
            .map(core_expr_from_syntax)
            .collect::<Option<Vec<_>>>()?,
        effects: super::core_intrinsic_lowering::core_receiver_mutation_effect_set(),
    })
}

/// Converts receiver calls that have no typed intrinsic owner into VM calls.
fn core_syntax_receiver_call_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::Call) || expr.remote.is_some() {
        return None;
    }
    let (callee, args) = expr.children.split_first()?;
    if !matches!(callee.kind, SyntaxExprKind::FieldAccess) {
        return None;
    }
    let method = callee.text.as_deref()?;
    if core_syntax_mutable_receiver_method(method) && expr.type_args.is_empty() {
        return None;
    }
    let receiver = callee.children.first()?;
    let mut lowered_args = Vec::with_capacity(args.len() + 1);
    lowered_args.push(core_expr_from_syntax(receiver)?);
    lowered_args.extend(
        args.iter()
            .map(core_expr_from_syntax)
            .collect::<Option<Vec<_>>>()?,
    );
    Some(CoreExpr::RemoteCall {
        type_args: expr
            .type_args
            .iter()
            .map(|ty| core_type_from_text(&ty.text))
            .collect::<Option<Vec<_>>>()?,
        module: "__receiver__".to_string(),
        function: method.to_string(),
        args: lowered_args,
    })
}

/// Returns whether a receiver method mutates the receiver in CoreIR.
fn core_syntax_mutable_receiver_method(method: &str) -> bool {
    matches!(
        method,
        "push"
            | "clear"
            | "put"
            | "remove"
            | "set_at"
            | "swap"
            | "add"
            | "update"
            | "cast"
            | "cancel"
            | "dispose"
            | "stop"
    )
}

/// Converts syntax-output expression children into typed Core expression children.
///
/// Inputs:
/// - `expr`: syntax-output parent expression whose children should be lowered.
///
/// Output:
/// - `Some(Vec<CoreExpr>)` when every child is in the current typed subset.
/// - `None` when at least one child is not yet representable as a typed Core
///   expression.
///
/// Transformation:
/// - Recursively lowers children and fails the parent conversion if any child
///   remains unsupported.
fn core_exprs_from_syntax_children(expr: &SyntaxExprOutput) -> Option<Vec<CoreExpr>> {
    expr.children.iter().map(core_expr_from_syntax).collect()
}

/// Converts a syntax-output cast expression into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output cast with one source child and target type text.
///
/// Output:
/// - `Some(CoreExpr::Cast)` when the source expression and target type are
///   both representable in CoreIR.
/// - `None` when the syntax shape is malformed or unsupported.
///
/// Transformation:
/// - Preserves `as` as an explicit backend-neutral conversion boundary without
///   choosing runtime conversion semantics. Typechecking decides whether the
///   boundary is already assignment-compatible or needs conversion traits.
fn core_cast_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::Cast) || expr.children.len() != 1 {
        return None;
    }

    Some(CoreExpr::Cast {
        expr: Box::new(core_expr_from_syntax(&expr.children[0])?),
        target_type: core_type_from_text(expr.text.as_deref()?)?,
    })
}

/// Converts a syntax-output list-cons expression into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output list-cons expression with head and tail children.
///
/// Output:
/// - `Some(CoreExpr::ListCons)` when both head and tail lower to typed Core
///   expressions.
/// - `None` when the shape is not list-cons or either side remains unsupported.
///
/// Transformation:
/// - Preserves the structural cons expression as a backend-agnostic head/tail
///   Core node without using list rendering syntax.
fn core_list_cons_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::ListCons) || expr.children.len() != 2 {
        return None;
    }

    Some(CoreExpr::ListCons {
        head: Box::new(core_expr_from_syntax(&expr.children[0])?),
        tail: Box::new(core_expr_from_syntax(&expr.children[1])?),
    })
}

/// Converts a syntax-output index expression into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output index expression with receiver and index children.
///
/// Output:
/// - `Some(CoreExpr::Call)` to the canonical `IndexGet.get_at` trait method
///   when both receiver and index lower into typed Core expressions.
/// - `None` when the shape is not index syntax, has the wrong child count, or
///   either child remains unsupported.
///
/// Transformation:
/// - Desugars bracket reads into the target-neutral trait call shape selected
///   by the typechecker. This keeps CoreIR from preserving raw bracket syntax
///   while still avoiding any list, tuple, map, or backend-specific lookup
///   semantics.
fn core_index_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::Index) || expr.children.len() != 2 {
        return None;
    }

    Some(CoreExpr::Call {
        type_args: Vec::new(),
        function: "IndexGet.get_at".to_string(),
        args: vec![
            core_expr_from_syntax(&expr.children[0])?,
            core_expr_from_syntax(&expr.children[1])?,
        ],
    })
}

/// Converts syntax-output indexed assignment into a typed Core trait call.
///
/// Inputs:
/// - `expr`: syntax-output `IndexAssign` node with collection, index, and value
///   children.
///
/// Output:
/// - `Some(CoreExpr::Call)` to the canonical `IndexSet.set_at` trait method
///   when every child lowers into typed Core.
/// - `None` when the shape is not indexed assignment syntax, has the wrong
///   child count, or any child remains outside the current Core subset.
///
/// Transformation:
/// - Desugars bracket assignment into the target-neutral trait call shape
///   selected by the typechecker. This preserves backend neutrality while
///   leaving receiver rebinding details to target-specific lowering.
fn core_index_assign_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::IndexAssign) || expr.children.len() != 3 {
        return None;
    }

    Some(CoreExpr::Call {
        type_args: Vec::new(),
        function: "IndexSet.set_at".to_string(),
        args: vec![
            core_expr_from_syntax(&expr.children[0])?,
            core_expr_from_syntax(&expr.children[1])?,
            core_expr_from_syntax(&expr.children[2])?,
        ],
    })
}

/// Converts a syntax-output list comprehension into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output list comprehension with yielded expression, source
///   expression, one generator pattern, and optional guard child.
///
/// Output:
/// - `Some(CoreExpr::ListComprehension)` when yield/source/guard expressions
///   and generator pattern all lower into typed Core.
/// - `None` when the node is not a list comprehension, has unsupported child
///   shape, or carries unsupported pattern/expression payloads.
///
/// Transformation:
/// - Preserves the generator pattern, source expression, yielded expression,
///   and optional guard as backend-neutral CoreIR without choosing backend
///   comprehension semantics.
fn core_list_comprehension_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::ListComprehension)
        || expr.patterns.is_empty()
        || expr.children.len() < expr.patterns.len() + 1
    {
        return None;
    }

    let generators = expr
        .patterns
        .iter()
        .zip(expr.children.iter().skip(1))
        .map(|(pattern, source)| {
            Some(CoreListComprehensionGenerator {
                pattern: core_pattern_from_syntax(pattern)?,
                source: core_expr_from_syntax(source)?,
            })
        })
        .collect::<Option<Vec<_>>>()?;

    Some(CoreExpr::ListComprehension {
        expr: Box::new(core_expr_from_syntax(&expr.children[0])?),
        generators,
        guards: expr
            .children
            .iter()
            .skip(expr.patterns.len() + 1)
            .map(core_expr_from_syntax)
            .collect::<Option<Vec<_>>>()?,
        lift: expr.comprehension_lift.clone(),
    })
}

/// Converts a syntax-output let expression into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output let expression whose patterns are binding patterns
///   and whose children are binding values plus a required final body.
///
/// Output:
/// - `Some(CoreExpr::Let)` for ordinary bindings or nested `CoreExpr::Case`
///   nodes for a refutable group with shared fallback clauses.
/// - `None` when the syntax-output shape is malformed or any child remains
///   unsupported.
///
/// Transformation:
/// - Pairs each binding pattern with its value child and lowers the final child
///   as the explicit result expression. A shared `else` lowers each binding to
///   one case whose success branch continues to the next binding and whose
///   failure branches reuse the shared clauses.
fn core_let_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::Let)
        || expr.patterns.is_empty()
        || expr.children.len() != expr.patterns.len() + 1
    {
        return None;
    }

    let bindings = expr
        .patterns
        .iter()
        .zip(expr.children.iter())
        .enumerate()
        .map(|(index, (pattern, value))| {
            Some((
                CoreLetBinding {
                    pattern: core_pattern_from_syntax(pattern)?,
                    value: core_expr_from_syntax(value)?,
                },
                match expr.let_guards.get(index).and_then(Option::as_deref) {
                    Some(guard) => Some(core_expr_from_syntax(guard)?),
                    None => None,
                },
            ))
        })
        .collect::<Option<Vec<_>>>()?;

    let body = core_expr_from_syntax(expr.children.get(expr.patterns.len())?)?;

    if !expr.clauses.is_empty() {
        let fallback_clauses = expr
            .clauses
            .iter()
            .map(core_case_clause_from_syntax)
            .collect::<Option<Vec<_>>>()?;
        return bindings
            .into_iter()
            .rev()
            .try_fold(body, |continuation, (binding, guard)| {
                if matches!(&binding.pattern, CorePattern::Wildcard) && guard.is_none() {
                    return Some(CoreExpr::Let {
                        bindings: vec![binding],
                        body: Box::new(continuation),
                    });
                }
                let mut clauses = Vec::with_capacity(fallback_clauses.len() + 1);
                clauses.push(CoreCaseClause {
                    pattern: binding.pattern,
                    guard,
                    body: continuation,
                });
                clauses.extend(fallback_clauses.iter().cloned());
                Some(CoreExpr::Case {
                    scrutinee: Box::new(binding.value),
                    clauses,
                })
            });
    }

    let bindings = bindings
        .into_iter()
        .map(|(binding, guard)| guard.is_none().then_some(binding))
        .collect::<Option<Vec<_>>>()?;
    Some(CoreExpr::Let {
        bindings,
        body: Box::new(body),
    })
}

/// Converts syntax-output map-expression fields into typed Core map fields.
///
/// Inputs:
/// - `expr`: syntax-output map expression whose fields should be lowered.
///
/// Output:
/// - `Some(Vec<CoreMapExprField>)` when every field value lowers to a typed
///   Core expression.
/// - `None` when the expression has non-map syntax or any field value remains
///   unsupported.
///
/// Transformation:
/// - Preserves field keys and required/optional source mode, while recursively
///   lowering field value expressions into backend-agnostic CoreIR.
fn core_map_expr_fields_from_syntax(expr: &SyntaxExprOutput) -> Option<Vec<CoreMapExprField>> {
    if !matches!(expr.kind, SyntaxExprKind::Map) {
        return None;
    }

    expr.fields
        .iter()
        .map(|field| {
            core_expr_from_syntax(&field.value).map(|value| CoreMapExprField {
                key: field.key.clone(),
                required: field.required,
                value,
            })
        })
        .collect()
}

/// Converts a syntax-output record construction into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output record construction with a record name and fields.
///
/// Output:
/// - `Some(CoreExpr::RecordConstruct)` when every field value lowers to typed
///   Core and the record name is present.
/// - `None` when the shape is not record construction, the name is missing, or
///   any field value remains unsupported.
///
/// Transformation:
/// - Preserves record identity and field assignments as semantic CoreIR data,
///   while recursively lowering field values into typed Core expressions.
fn core_record_construct_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::RecordConstruct) {
        return None;
    }

    Some(CoreExpr::RecordConstruct {
        name: expr.text.clone()?,
        fields: core_record_expr_fields_from_syntax(expr)?,
    })
}

/// Converts syntax-output record-construction fields into typed Core fields.
///
/// Inputs:
/// - `expr`: syntax-output record construction whose fields should be lowered.
///
/// Output:
/// - `Some(Vec<CoreRecordExprField>)` when every field value lowers.
/// - `None` when any field value remains unsupported.
///
/// Transformation:
/// - Uses canonical field names after source visibility checking and preserves
///   assignment mode while lowering values into backend-agnostic CoreIR.
fn core_record_expr_fields_from_syntax(
    expr: &SyntaxExprOutput,
) -> Option<Vec<CoreRecordExprField>> {
    expr.fields
        .iter()
        .map(|field| {
            core_expr_from_syntax(&field.value).map(|value| CoreRecordExprField {
                key: split_private_field_spelling(&field.key).0.to_string(),
                required: field.required,
                value,
            })
        })
        .collect()
}

/// Converts a syntax-output field access into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output field access with exactly one receiver child and
///   field text.
///
/// Output:
/// - `Some(CoreExpr::FieldAccess)` when the receiver lowers into typed Core and
///   the field name is present.
/// - `None` when the shape is not field access, has the wrong child count, or
///   the receiver is outside the current typed Core subset.
///
/// Transformation:
/// - Preserves the field-access receiver and source field name as
///   backend-neutral CoreIR, without resolving struct layout or emitting record
///   access syntax.
fn core_field_access_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::FieldAccess) || expr.children.len() != 1 {
        return None;
    }

    Some(CoreExpr::FieldAccess {
        base: Box::new(core_expr_from_syntax(&expr.children[0])?),
        field: split_private_field_spelling(expr.text.as_deref()?)
            .0
            .to_string(),
    })
}

/// Converts a syntax-output record access into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output record access with exactly one receiver child and
///   `RecordName.field` text.
///
/// Output:
/// - `Some(CoreExpr::RecordAccess)` when the receiver lowers into typed Core
///   and both record name and field name are present.
/// - `None` when the shape is not record access, has the wrong child count,
///   carries malformed access text, or has an unsupported receiver.
///
/// Transformation:
/// - Splits the syntax-output access label into record identity and field name,
///   then preserves both with the recursively lowered receiver as
///   backend-neutral CoreIR.
fn core_record_access_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::RecordAccess) || expr.children.len() != 1 {
        return None;
    }

    let text = expr.text.as_deref()?;
    let (name, field) = text.split_once('.')?;
    if name.is_empty() || field.is_empty() {
        return None;
    }

    Some(CoreExpr::RecordAccess {
        base: Box::new(core_expr_from_syntax(&expr.children[0])?),
        name: name.to_string(),
        field: split_private_field_spelling(field).0.to_string(),
    })
}

/// Converts a syntax-output record update into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output record update with exactly one receiver child,
///   record-name text, and expression-valued update fields.
///
/// Output:
/// - `Some(CoreExpr::RecordUpdate)` when the receiver and every update value
///   lower into typed Core and the record name is present.
/// - `None` when the shape is not record update, has the wrong child count,
///   lacks record identity, or contains unsupported receiver/field expressions.
///
/// Transformation:
/// - Preserves update receiver, record identity, and field assignments as a
///   backend-neutral CoreIR update node without lowering into construction or
///   backend record syntax.
fn core_record_update_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::RecordUpdate) || expr.children.len() != 1 {
        return None;
    }

    Some(CoreExpr::RecordUpdate {
        base: Box::new(core_expr_from_syntax(&expr.children[0])?),
        name: expr.text.clone()?,
        fields: core_record_expr_fields_from_syntax(expr)?,
    })
}

/// Converts a syntax-output template instantiation into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output template instantiation with template name text and
///   expression-valued prop fields.
///
/// Output:
/// - `Some(CoreExpr::TemplateInstantiate)` when the template name is present
///   and every prop value lowers into typed Core.
/// - `None` when the node is not template instantiation syntax, lacks template
///   identity, or contains unsupported prop value expressions.
///
/// Transformation:
/// - Preserves template identity and prop assignments as backend-neutral CoreIR
///   without treating the node as record construction.
fn core_template_instantiate_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::TemplateInstantiate) {
        return None;
    }

    Some(CoreExpr::TemplateInstantiate {
        name: expr.text.clone()?,
        fields: core_record_expr_fields_from_syntax(expr)?,
    })
}

/// Converts a syntax-output remote function reference into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output remote function reference carrying module, function,
///   and arity metadata.
///
/// Output:
/// - `Some(CoreExpr::RemoteFunRef)` when module and function names are present.
/// - `None` when the syntax-output node has the wrong kind or missing metadata.
///
/// Transformation:
/// - Preserves the remote function identity as backend-neutral CoreIR metadata
///   without converting it into a call or backend function object.
fn core_remote_fun_ref_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::RemoteFunRef) {
        return None;
    }

    Some(CoreExpr::RemoteFunRef {
        module: expr.remote.clone()?,
        function: expr.text.clone()?,
        arity: expr.arity,
    })
}

/// Converts a syntax-output unary operation into typed Core.
///
/// Inputs:
/// - `expr`: syntax-output unary operator expression with one operand child
///   and an operator payload.
///
/// Output:
/// - `Some(CoreExpr::UnaryOp)` when the operator exists and the operand lowers
///   into typed Core.
/// - `None` when the shape is not unary, has the wrong child count, lacks an
///   operator, or has an unsupported operand expression.
///
/// Transformation:
/// - Preserves the normalized unary operator token and recursively lowered
///   operand as backend-neutral CoreIR.
fn core_unary_op_expr_from_syntax(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    if !matches!(expr.kind, SyntaxExprKind::UnaryOp) || expr.children.len() != 1 {
        return None;
    }

    Some(CoreExpr::UnaryOp {
        operator: expr.operator.clone()?,
        operand: Box::new(core_expr_from_syntax(&expr.children[0])?),
    })
}

/// Converts syntax-output case clauses into typed Core case clauses.
///
/// Inputs:
/// - `expr`: syntax-output case expression whose clauses should be lowered.
///
/// Output:
/// - `Some(Vec<CoreCaseClause>)` when every branch has one covered pattern,
///   has a covered body expression, and has either no guard or a covered guard
///   expression.
/// - `None` when any branch still needs unsupported patterns, richer bodies,
///   unsupported guards, or richer body modeling.
///
/// Transformation:
/// - Recursively lowers branch patterns and bodies into typed Core payloads and
///   fails the whole case conversion if any branch remains unsupported.
fn core_case_clauses_from_syntax(expr: &SyntaxExprOutput) -> Option<Vec<CoreCaseClause>> {
    expr.clauses
        .iter()
        .map(core_case_clause_from_syntax)
        .collect()
}

mod try_if;

use try_if::*;
