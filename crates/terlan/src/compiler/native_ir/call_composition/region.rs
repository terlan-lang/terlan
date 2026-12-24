//! Composed call-region construction and resume rewriting.

use super::*;
use crate::terlan_typeck::{CoreIntrinsicCall, CoreMapExprField, CoreRecordExprField};

#[cfg(test)]
#[path = "dynamic_arguments_test.rs"]
mod dynamic_arguments_test;

pub(in crate::compiler::native_ir) fn composed_call_region<F>(
    expr: &CoreExpr,
    suspending: &HashSet<(String, usize)>,
    is_composable: &F,
    reserved: &HashMap<String, usize>,
) -> Option<CallRegion>
where
    F: Fn(&str, usize) -> bool,
{
    composed_call_region_at(
        expr,
        suspending,
        is_composable,
        "$native_call_result",
        reserved,
    )
}

/// Return a call only when it completes the entire expression. Splitting
/// an operand would also require preserving its enclosing evaluation context.
pub(in crate::compiler::native_ir) fn direct_call_region<F>(
    expr: &CoreExpr,
    suspending: &HashSet<(String, usize)>,
    is_composable: &F,
    result_name: &str,
) -> Option<CallRegion>
where
    F: Fn(&str, usize) -> bool,
{
    let (target, args) = match expr {
        CoreExpr::Call {
            function,
            args,
            type_args,
        } if type_args.is_empty()
            && is_composable(function, args.len())
            && args.iter().all(|arg| !may_suspend(arg, suspending)) =>
        {
            (CallTarget::Direct(function.clone()), args)
        }
        CoreExpr::FunctionCall { callee, args }
            if !may_suspend(callee, suspending)
                && args.iter().all(|arg| !may_suspend(arg, suspending)) =>
        {
            (CallTarget::Dynamic(callee.clone()), args)
        }
        _ => return None,
    };
    Some(CallRegion {
        prefix: Vec::new(),
        target,
        args: args.clone(),
        resume: CoreExpr::Var(result_name.to_owned()),
        result_name: result_name.to_owned(),
        gates: Vec::new(),
        join: None,
    })
}

fn composed_call_region_at<F>(
    expr: &CoreExpr,
    suspending: &HashSet<(String, usize)>,
    is_composable: &F,
    result_name: &str,
    reserved: &HashMap<String, usize>,
) -> Option<CallRegion>
where
    F: Fn(&str, usize) -> bool,
{
    if let Some(region) = direct_call_region(expr, suspending, is_composable, result_name) {
        return Some(region);
    }
    match expr {
        CoreExpr::FunctionCall { callee, args } => composed_argument_region(
            std::iter::once(callee.as_ref()).chain(args),
            suspending,
            is_composable,
            result_name,
            reserved,
            OperandKind::Dynamic,
            |mut values| CoreExpr::FunctionCall {
                callee: Box::new(values.remove(0)),
                args: values,
            },
        ),
        CoreExpr::Call {
            function,
            args,
            type_args,
        } if (!suspending.contains(&(function.clone(), args.len()))
            || is_composable(function, args.len()))
            && !args.is_empty() =>
        {
            composed_argument_region(
                args.iter(),
                suspending,
                is_composable,
                result_name,
                reserved,
                OperandKind::Direct,
                |args| CoreExpr::Call {
                    type_args: type_args.clone(),
                    function: function.clone(),
                    args,
                },
            )
        }
        CoreExpr::RemoteCall {
            module,
            function,
            args,
            type_args,
        } => composed_argument_region(
            args.iter(),
            suspending,
            is_composable,
            result_name,
            reserved,
            OperandKind::Remote,
            |args| CoreExpr::RemoteCall {
                type_args: type_args.clone(),
                module: module.clone(),
                function: function.clone(),
                args,
            },
        ),
        // A process transition belongs after its arguments have resumed.
        CoreExpr::Intrinsic(call) => composed_argument_region(
            call.args.iter(),
            suspending,
            is_composable,
            result_name,
            reserved,
            OperandKind::Intrinsic,
            |args| {
                CoreExpr::Intrinsic(CoreIntrinsicCall {
                    id: call.id.clone(),
                    args,
                    effects: call.effects.clone(),
                    return_type: call.return_type.clone(),
                    span: call.span,
                })
            },
        ),
        CoreExpr::ConstructorCall {
            type_args,
            constructor,
            constructor_identity,
            args,
        } => composed_argument_region(
            args.iter(),
            suspending,
            is_composable,
            result_name,
            reserved,
            OperandKind::Constructor,
            |args| CoreExpr::ConstructorCall {
                type_args: type_args.clone(),
                constructor: constructor.clone(),
                constructor_identity: constructor_identity.clone(),
                args,
            },
        ),
        CoreExpr::Tuple(items) | CoreExpr::List(items) => composed_argument_region(
            items.iter(),
            suspending,
            is_composable,
            result_name,
            reserved,
            OperandKind::Sequence,
            |items| {
                if matches!(expr, CoreExpr::Tuple(_)) {
                    CoreExpr::Tuple(items)
                } else {
                    CoreExpr::List(items)
                }
            },
        ),
        CoreExpr::Map(fields) => composed_argument_region(
            fields.iter().map(|f| &f.value),
            suspending,
            is_composable,
            result_name,
            reserved,
            OperandKind::Map,
            |values| {
                CoreExpr::Map(
                    fields
                        .iter()
                        .zip(values)
                        .map(|(field, value)| CoreMapExprField {
                            key: field.key.clone(),
                            required: field.required,
                            value,
                        })
                        .collect(),
                )
            },
        ),
        CoreExpr::RecordConstruct { name, fields } => composed_argument_region(
            fields.iter().map(|f| &f.value),
            suspending,
            is_composable,
            result_name,
            reserved,
            OperandKind::Record,
            |values| CoreExpr::RecordConstruct {
                name: name.clone(),
                fields: fields
                    .iter()
                    .zip(values)
                    .map(|(field, value)| CoreRecordExprField {
                        key: field.key.clone(),
                        required: field.required,
                        value,
                    })
                    .collect(),
            },
        ),
        CoreExpr::UnaryOp { operator, operand } => {
            let region =
                composed_call_region_at(operand, suspending, is_composable, result_name, reserved)?;
            Some(map_region_resumes(region, |resume| CoreExpr::UnaryOp {
                operator: operator.clone(),
                operand: Box::new(resume),
            }))
        }
        CoreExpr::Cast { expr, target_type } => {
            let region =
                composed_call_region_at(expr, suspending, is_composable, result_name, reserved)?;
            Some(map_region_resumes(region, |resume| CoreExpr::Cast {
                expr: Box::new(resume),
                target_type: target_type.clone(),
            }))
        }
        CoreExpr::FieldAccess { base, field } => {
            let region =
                composed_call_region_at(base, suspending, is_composable, result_name, reserved)?;
            Some(map_region_resumes(region, |resume| CoreExpr::FieldAccess {
                base: Box::new(resume),
                field: field.clone(),
            }))
        }
        CoreExpr::RecordAccess { base, name, field } => {
            let region =
                composed_call_region_at(base, suspending, is_composable, result_name, reserved)?;
            Some(map_region_resumes(region, |resume| {
                CoreExpr::RecordAccess {
                    base: Box::new(resume),
                    name: name.clone(),
                    field: field.clone(),
                }
            }))
        }
        CoreExpr::ListCons { head, tail } => {
            if let Some(region) =
                composed_call_region_at(head, suspending, is_composable, result_name, reserved)
            {
                return Some(map_region_resumes(region, |resume| CoreExpr::ListCons {
                    head: Box::new(resume),
                    tail: tail.clone(),
                }));
            }
            if may_suspend(head, suspending) {
                return None;
            }
            let mut region =
                composed_call_region_at(tail, suspending, is_composable, result_name, reserved)?;
            let head_name =
                unique_prefix_name("$native_list_head", &occupied_names(&region), reserved);
            region.prefix.insert(
                0,
                CoreLetBinding {
                    pattern: CorePattern::Var(head_name.clone()),
                    value: head.as_ref().clone(),
                },
            );
            Some(map_region_resumes(region, |resume| CoreExpr::ListCons {
                head: Box::new(CoreExpr::Var(head_name.clone())),
                tail: Box::new(resume),
            }))
        }
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => {
            if let Some(region) =
                composed_call_region_at(left, suspending, is_composable, result_name, reserved)
            {
                return Some(map_region_resumes(region, |resume| CoreExpr::BinaryOp {
                    operator: operator.clone(),
                    left: Box::new(resume),
                    right: right.clone(),
                }));
            }
            if may_suspend(left, suspending) {
                return None;
            }
            let mut region =
                composed_call_region_at(right, suspending, is_composable, result_name, reserved)?;
            if matches!(operator.as_str(), "and" | "or") {
                // A join belongs to the expression that produced it. An
                // outer bypass must not feed that inner result slot. Keep
                // this branch boundary for structured-control lowering.
                if region.join.is_some() {
                    return None;
                }
                let gated_prefix = std::mem::take(&mut region.prefix);
                let call_when_true = operator == "and";
                // These literals are introduced after type checking. Preserve
                // the source-level Bool type explicitly; a bare Core atom
                // would otherwise be inferred as NativeType::Atom at the
                // shared short-circuit join.
                let bypass_resume = CoreExpr::Cast {
                    expr: Box::new(CoreExpr::Atom(
                        if operator == "or" { "true" } else { "false" }.to_string(),
                    )),
                    target_type: CoreType::Bool,
                };
                if gated_prefix.is_empty()
                    && region.gates.first().is_some_and(|gate| {
                        gate.call_when_true == call_when_true && gate.bypass_resume == bypass_resume
                    })
                {
                    let gate = &mut region.gates[0];
                    gate.condition = CoreExpr::BinaryOp {
                        operator: operator.clone(),
                        left: left.clone(),
                        right: Box::new(gate.condition.clone()),
                    };
                    return Some(region);
                }
                region.gates.insert(
                    0,
                    CallGate {
                        condition: left.as_ref().clone(),
                        call_when_true,
                        prefix: gated_prefix,
                        bypass_resume,
                    },
                );
                return Some(region);
            }
            let left_name =
                unique_prefix_name("$native_call_left", &occupied_names(&region), reserved);
            let left_binding = CoreLetBinding {
                pattern: CorePattern::Var(left_name.clone()),
                value: left.as_ref().clone(),
            };
            region.prefix.insert(0, left_binding);
            Some(map_region_resumes(region, |resume| CoreExpr::BinaryOp {
                operator: operator.clone(),
                left: Box::new(CoreExpr::Var(left_name.clone())),
                right: Box::new(resume),
            }))
        }
        CoreExpr::If { clauses } if !clauses.is_empty() => {
            let (first, remaining) = clauses
                .split_first()
                .expect("nonempty conditional checked by match guard");
            if let Some(region) = composed_call_region_at(
                &first.condition,
                suspending,
                is_composable,
                result_name,
                reserved,
            ) {
                return Some(map_region_resumes(region, |resume| {
                    let mut clauses = clauses.clone();
                    clauses[0].condition = resume;
                    CoreExpr::If { clauses }
                }));
            }
            if may_suspend(&first.condition, suspending) {
                return None;
            }
            if let Some(mut region) = composed_call_region_at(
                &first.body,
                suspending,
                is_composable,
                result_name,
                reserved,
            ) {
                if remaining.is_empty() {
                    if let Some(mut prefix) =
                        unconditional_true_prefix(&first.condition, suspending)
                    {
                        prefix.append(&mut region.prefix);
                        region.prefix = prefix;
                        return Some(region);
                    }
                }
                if region.join.is_some() {
                    return None;
                }
                let gated_prefix = std::mem::take(&mut region.prefix);
                region.gates.insert(
                    0,
                    CallGate {
                        condition: first.condition.clone(),
                        call_when_true: true,
                        prefix: gated_prefix,
                        bypass_resume: CoreExpr::If {
                            clauses: remaining.to_vec(),
                        },
                    },
                );
                return Some(region);
            }
            if may_suspend(&first.body, suspending) {
                return None;
            }
            if remaining.is_empty() {
                return None;
            }
            let mut region = composed_call_region_at(
                &CoreExpr::If {
                    clauses: remaining.to_vec(),
                },
                suspending,
                is_composable,
                result_name,
                reserved,
            )?;
            if region.join.is_some() {
                return None;
            }
            let gated_prefix = std::mem::take(&mut region.prefix);
            region.gates.insert(
                0,
                CallGate {
                    condition: first.condition.clone(),
                    call_when_true: false,
                    prefix: gated_prefix,
                    bypass_resume: first.body.clone(),
                },
            );
            Some(region)
        }
        CoreExpr::Let { bindings, body } if !bindings.is_empty() => {
            for (binding_index, binding) in bindings.iter().enumerate() {
                let Some(mut region) = composed_call_region_at(
                    &binding.value,
                    suspending,
                    is_composable,
                    result_name,
                    reserved,
                ) else {
                    if may_suspend(&binding.value, suspending) {
                        return None;
                    }
                    continue;
                };
                let mut evaluated_prefix = bindings[..binding_index].to_vec();
                evaluated_prefix.append(&mut region.prefix);
                region.prefix = evaluated_prefix;
                return Some(map_region_resumes(region, |resume| {
                    let mut bindings = bindings[binding_index..].to_vec();
                    bindings[0].value = resume;
                    CoreExpr::Let {
                        bindings,
                        body: body.clone(),
                    }
                }));
            }
            let mut region =
                composed_call_region_at(body, suspending, is_composable, result_name, reserved)?;
            let mut evaluated_prefix = bindings.clone();
            evaluated_prefix.append(&mut region.prefix);
            region.prefix = evaluated_prefix;
            Some(region)
        }
        CoreExpr::Case { scrutinee, clauses } => {
            let region = composed_call_region_at(
                scrutinee,
                suspending,
                is_composable,
                result_name,
                reserved,
            )?;
            Some(map_region_resumes(region, |resume| CoreExpr::Case {
                scrutinee: Box::new(resume),
                clauses: clauses.clone(),
            }))
        }
        _ => None,
    }
}

fn is_checked_atom_literal(value: &CoreExpr) -> bool {
    match value {
        CoreExpr::Atom(_) => true,
        CoreExpr::Cast { expr, .. } => is_checked_atom_literal(expr),
        _ => false,
    }
}

enum OperandKind {
    Dynamic,
    Direct,
    Remote,
    Intrinsic,
    Constructor,
    Sequence,
    Map,
    Record,
}

impl OperandKind {
    fn prefix(&self) -> &'static str {
        match self {
            Self::Dynamic => "$native_dynamic_arg",
            Self::Direct => "$native_call_arg",
            Self::Remote => "$native_remote_arg",
            Self::Intrinsic => "$native_intrinsic_arg",
            Self::Constructor => "$native_constructor_arg",
            Self::Sequence => "$native_sequence_item",
            Self::Map => "$native_map_field",
            Self::Record => "$native_record_field",
        }
    }
}

/// Reserve lexical names once per suspension. The operand index already
/// disambiguates siblings, so no earlier generated bindings need rescanning.
fn occupied_names(region: &CallRegion) -> HashSet<String> {
    let mut used = free_variables(&region.resume);
    for gate in &region.gates {
        used.extend(free_variables(&gate.condition));
        used.extend(free_variables(&gate.bypass_resume));
    }
    for binding in &region.prefix {
        if let CorePattern::Var(name) = &binding.pattern {
            used.insert(name.clone());
        }
    }
    used
}

fn unique_prefix_name(
    base: &str,
    used: &HashSet<String>,
    reserved: &HashMap<String, usize>,
) -> String {
    (0usize..)
        .map(|index| format!("{base}_{index}"))
        .find(|name| !used.contains(name) && !reserved.contains_key(name))
        .expect("generated prefix name space is unbounded")
}

/// Borrow operands until the first suspension. Evaluate the preceding
/// values once in source order and copy only the untouched suffix into
/// the continuation. A short-circuit gate and a direct resume are exclusive.
fn composed_argument_region<'a, F>(
    args: impl Iterator<Item = &'a CoreExpr> + Clone,
    suspending: &HashSet<(String, usize)>,
    is_composable: &F,
    result_name: &str,
    reserved: &HashMap<String, usize>,
    kind: OperandKind,
    rebuild: impl FnOnce(Vec<CoreExpr>) -> CoreExpr,
) -> Option<CallRegion>
where
    F: Fn(&str, usize) -> bool,
{
    let mut remaining = args.clone();
    for (index, arg) in remaining.by_ref().enumerate() {
        let Some(mut region) =
            composed_call_region_at(arg, suspending, is_composable, result_name, reserved)
        else {
            if may_suspend(arg, suspending) {
                return None;
            }
            continue;
        };
        let mut resumed = Vec::with_capacity(index + 1 + remaining.size_hint().0);
        if index != 0 {
            let used = occupied_names(&region);
            let mut prefix = Vec::with_capacity(index + region.prefix.len());
            for (i, earlier) in args.take(index).enumerate() {
                // Valued-union tags must stay literal for the resumed tuple.
                if matches!(kind, OperandKind::Sequence) && is_checked_atom_literal(earlier) {
                    resumed.push(earlier.clone());
                    continue;
                }
                let name = unique_prefix_name(&format!("{}_{i}", kind.prefix()), &used, reserved);
                prefix.push(CoreLetBinding {
                    pattern: CorePattern::Var(name.clone()),
                    value: earlier.clone(),
                });
                resumed.push(CoreExpr::Var(name));
            }
            prefix.append(&mut region.prefix);
            region.prefix = prefix;
        }
        return Some(map_region_resumes(region, |resume| {
            resumed.push(resume);
            resumed.extend(remaining.cloned());
            rebuild(resumed)
        }));
    }
    None
}

/// Applies one surrounding evaluation context to both the call result and its
/// short-circuit bypass result.
fn map_region_resumes(
    mut region: CallRegion,
    map: impl FnOnce(CoreExpr) -> CoreExpr,
) -> CallRegion {
    if let Some(mut join) = region.join.take() {
        join.resume = map(join.resume);
        region.join = Some(join);
    } else if region.gates.is_empty() {
        region.resume = map(region.resume);
    } else {
        let result_name = unique_prefix_name(
            "$native_gate_result",
            &occupied_names(&region),
            &HashMap::new(),
        );
        region.join = Some(CallJoin {
            result_name: result_name.clone(),
            resume: map(CoreExpr::Var(result_name)),
        });
    }
    region
}
