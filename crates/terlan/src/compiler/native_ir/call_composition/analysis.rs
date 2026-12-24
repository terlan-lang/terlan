//! Native expression suspension and continuation analysis.

use super::*;

pub(in crate::compiler::native_ir) fn has_uncomposed_suspending_call(
    expr: &NativeExpr,
    suspending: &HashSet<usize>,
) -> bool {
    match expr {
        NativeExpr::Call { function, args } => {
            suspending.contains(function)
                || args
                    .iter()
                    .any(|arg| has_uncomposed_suspending_call(arg, suspending))
        }
        NativeExpr::Construct { fields, .. } => fields
            .iter()
            .any(|field| has_uncomposed_suspending_call(field, suspending)),
        NativeExpr::ManagedOperation { args, .. }
        | NativeExpr::ContinuationTailCall { args, .. }
        | NativeExpr::TailCall { args, .. } => args
            .iter()
            .any(|arg| has_uncomposed_suspending_call(arg, suspending)),
        NativeExpr::MakeClosure { captures, .. } => captures
            .iter()
            .any(|capture| has_uncomposed_suspending_call(capture, suspending)),
        NativeExpr::InvokeClosure { callee, args, .. } => {
            has_uncomposed_suspending_call(callee, suspending)
                || args
                    .iter()
                    .any(|arg| has_uncomposed_suspending_call(arg, suspending))
        }
        NativeExpr::InvokeClosureThen {
            callee,
            args,
            values,
            ..
        } => {
            has_uncomposed_suspending_call(callee, suspending)
                || args
                    .iter()
                    .chain(values)
                    .any(|arg| has_uncomposed_suspending_call(arg, suspending))
        }
        NativeExpr::CallThen { args, values, .. }
        | NativeExpr::Suspend {
            arguments: args,
            values,
            ..
        } => args
            .iter()
            .chain(values)
            .any(|value| has_uncomposed_suspending_call(value, suspending)),
        NativeExpr::Neg(value)
        | NativeExpr::FloatNeg(value)
        | NativeExpr::FloatFloor(value)
        | NativeExpr::FloatCeil(value)
        | NativeExpr::Reraise(value)
        | NativeExpr::IntToFloat(value)
        | NativeExpr::Not(value) => has_uncomposed_suspending_call(value, suspending),
        NativeExpr::Binary { left, right, .. } => {
            has_uncomposed_suspending_call(left, suspending)
                || has_uncomposed_suspending_call(right, suspending)
        }
        NativeExpr::Let { bindings, body } => {
            bindings
                .iter()
                .any(|binding| has_uncomposed_suspending_call(binding, suspending))
                || has_uncomposed_suspending_call(body, suspending)
        }
        NativeExpr::If { clauses } => clauses.iter().any(|(condition, body)| {
            has_uncomposed_suspending_call(condition, suspending)
                || has_uncomposed_suspending_call(body, suspending)
        }),
        NativeExpr::Try {
            protected,
            success,
            failure,
            cleanup,
        } => {
            has_uncomposed_suspending_call(protected, suspending)
                || has_uncomposed_suspending_call(success, suspending)
                || has_uncomposed_suspending_call(failure, suspending)
                || cleanup
                    .iter()
                    .any(|value| has_uncomposed_suspending_call(value, suspending))
        }
        NativeExpr::Unit
        | NativeExpr::Int(_)
        | NativeExpr::Float(_)
        | NativeExpr::Bool(_)
        | NativeExpr::AtomLiteral(_)
        | NativeExpr::ManagedLiteral { .. }
        | NativeExpr::Param(_) => false,
    }
}

/// Proves that a lowered body cannot expose a scheduler transition.
///
/// A missing composed profile is not evidence of purity: it can also mean a
/// callee profile has not reached the current fixed-point phase. Only bodies
/// with no transition node, indirect invocation, or call into the known
/// suspending set may receive an explicit empty dynamic-call profile.
#[cfg(test)]
pub(in crate::compiler::native_ir) fn is_definitely_non_suspending(
    body: &NativeExpr,
    suspending: &HashSet<usize>,
) -> bool {
    non_suspending_with_targets(body, |function| !suspending.contains(function), None)
}

fn empty_profile(profile: &ComposedCallProfile) -> bool {
    profile.continuations.is_empty()
        && profile.entries.is_empty()
        && profile
            .tail_entries
            .entries()
            .values()
            .all(|list| list.is_empty())
}

/// Only a closed set of synchronous targets proves that a nested invocation
/// can complete without leaving its lexical scope. An unresolved signature or
/// a missing target set must defer the containing function's profile.
pub(in crate::compiler::native_ir) fn is_non_suspending_with_profiles(
    body: &NativeExpr,
    suspending: &HashSet<usize>,
    profiles: &HashMap<usize, ComposedCallProfile>,
    dynamic: &DynamicCallProfiles,
) -> bool {
    non_suspending_with_targets(
        body,
        |function| {
            !suspending.contains(function) || profiles.get(function).is_some_and(empty_profile)
        },
        Some(dynamic),
    )
}

fn non_suspending_with_targets(
    body: &NativeExpr,
    target_is_non_suspending: impl Fn(&usize) -> bool,
    dynamic: Option<&DynamicCallProfiles>,
) -> bool {
    let mut non_suspending = true;
    walk_native_expr(body, &mut |expr| match expr {
        NativeExpr::CallThen {
            failure: None,
            resumes,
            ..
        } if resumes.is_empty() => {}
        NativeExpr::InvokeClosureThen { resumes, .. } if resumes.is_empty() => {}
        NativeExpr::InvokeClosure {
            parameter_types,
            result_type,
            args,
            ..
        } => {
            non_suspending &= args.len() == parameter_types.len()
                && dynamic
                    .and_then(|profiles| {
                        profiles.get(&DynamicCallSignature {
                            parameters: parameter_types.clone(),
                            result: *result_type,
                        })
                    })
                    .is_some_and(|targets| {
                        !targets.is_empty()
                            && targets.iter().all(|target| empty_profile(&target.profile))
                    });
        }
        NativeExpr::Suspend { .. }
        | NativeExpr::CallThen { .. }
        | NativeExpr::InvokeClosureThen { .. }
        | NativeExpr::ContinuationTailCall { .. } => non_suspending = false,
        NativeExpr::TailCall {
            yield_continuation_id: Some(_),
            ..
        } => non_suspending = false,
        NativeExpr::Call { function, .. } | NativeExpr::TailCall { function, .. }
            if !target_is_non_suspending(function) =>
        {
            non_suspending = false;
        }
        _ => {}
    });
    non_suspending
}

pub(in crate::compiler::native_ir) fn rebase_callee_locals(
    body: &NativeExpr,
    callee_param_count: usize,
    caller_param_count: usize,
) -> NativeExpr {
    match body {
        NativeExpr::Param(index) if *index >= callee_param_count => {
            NativeExpr::Param(index.saturating_add(caller_param_count))
        }
        NativeExpr::Construct {
            descriptor,
            encoded_layout,
            fields,
        } => NativeExpr::Construct {
            descriptor: descriptor.clone(),
            encoded_layout: encoded_layout.clone(),
            fields: fields
                .iter()
                .map(|field| rebase_callee_locals(field, callee_param_count, caller_param_count))
                .collect(),
        },
        NativeExpr::ManagedOperation { encoded, args } => NativeExpr::ManagedOperation {
            encoded: encoded.clone(),
            args: args
                .iter()
                .map(|arg| rebase_callee_locals(arg, callee_param_count, caller_param_count))
                .collect(),
        },
        NativeExpr::MakeClosure { encoded, captures } => NativeExpr::MakeClosure {
            encoded: encoded.clone(),
            captures: captures
                .iter()
                .map(|capture| {
                    rebase_callee_locals(capture, callee_param_count, caller_param_count)
                })
                .collect(),
        },
        NativeExpr::InvokeClosure {
            callee,
            args,
            parameter_types,
            result_type,
        } => NativeExpr::InvokeClosure {
            callee: Box::new(rebase_callee_locals(
                callee,
                callee_param_count,
                caller_param_count,
            )),
            args: args
                .iter()
                .map(|arg| rebase_callee_locals(arg, callee_param_count, caller_param_count))
                .collect(),
            parameter_types: parameter_types.clone(),
            result_type: *result_type,
        },
        NativeExpr::InvokeClosureThen {
            callee,
            args,
            parameter_types,
            result_type,
            resumes,
            completion_continuation_id,
            completion_function,
            values,
        } => NativeExpr::InvokeClosureThen {
            callee: Box::new(rebase_callee_locals(
                callee,
                callee_param_count,
                caller_param_count,
            )),
            args: args
                .iter()
                .map(|arg| rebase_callee_locals(arg, callee_param_count, caller_param_count))
                .collect(),
            parameter_types: parameter_types.clone(),
            result_type: *result_type,
            resumes: resumes.clone(),
            completion_continuation_id: *completion_continuation_id,
            completion_function: *completion_function,
            values: values
                .iter()
                .map(|value| rebase_callee_locals(value, callee_param_count, caller_param_count))
                .collect(),
        },
        NativeExpr::Call { function, args } => NativeExpr::Call {
            function: *function,
            args: args
                .iter()
                .map(|arg| rebase_callee_locals(arg, callee_param_count, caller_param_count))
                .collect(),
        },
        NativeExpr::TailCall {
            function,
            args,
            yield_continuation_id,
        } => NativeExpr::TailCall {
            function: *function,
            args: args
                .iter()
                .map(|arg| rebase_callee_locals(arg, callee_param_count, caller_param_count))
                .collect(),
            yield_continuation_id: *yield_continuation_id,
        },
        NativeExpr::ContinuationTailCall {
            continuation_id,
            args,
        } => NativeExpr::ContinuationTailCall {
            continuation_id: *continuation_id,
            args: args
                .iter()
                .map(|arg| rebase_callee_locals(arg, callee_param_count, caller_param_count))
                .collect(),
        },
        NativeExpr::CallThen {
            failure,
            function,
            args,
            resumes,
            completion_continuation_id,
            completion_function,
            values,
        } => NativeExpr::CallThen {
            failure: *failure,
            function: *function,
            args: args
                .iter()
                .map(|arg| rebase_callee_locals(arg, callee_param_count, caller_param_count))
                .collect(),
            resumes: resumes.clone(),
            completion_continuation_id: *completion_continuation_id,
            completion_function: *completion_function,
            values: values
                .iter()
                .map(|value| rebase_callee_locals(value, callee_param_count, caller_param_count))
                .collect(),
        },
        NativeExpr::Neg(operand) => NativeExpr::Neg(Box::new(rebase_callee_locals(
            operand,
            callee_param_count,
            caller_param_count,
        ))),
        NativeExpr::FloatNeg(operand) => NativeExpr::FloatNeg(Box::new(rebase_callee_locals(
            operand,
            callee_param_count,
            caller_param_count,
        ))),
        NativeExpr::FloatFloor(operand) => NativeExpr::FloatFloor(Box::new(rebase_callee_locals(
            operand,
            callee_param_count,
            caller_param_count,
        ))),
        NativeExpr::FloatCeil(operand) => NativeExpr::FloatCeil(Box::new(rebase_callee_locals(
            operand,
            callee_param_count,
            caller_param_count,
        ))),
        NativeExpr::Reraise(operand) => NativeExpr::Reraise(Box::new(rebase_callee_locals(
            operand,
            callee_param_count,
            caller_param_count,
        ))),
        NativeExpr::IntToFloat(operand) => NativeExpr::IntToFloat(Box::new(rebase_callee_locals(
            operand,
            callee_param_count,
            caller_param_count,
        ))),
        NativeExpr::Not(operand) => NativeExpr::Not(Box::new(rebase_callee_locals(
            operand,
            callee_param_count,
            caller_param_count,
        ))),
        NativeExpr::Binary {
            operator,
            operand_type,
            left,
            right,
        } => NativeExpr::Binary {
            operator: *operator,
            operand_type: *operand_type,
            left: Box::new(rebase_callee_locals(
                left,
                callee_param_count,
                caller_param_count,
            )),
            right: Box::new(rebase_callee_locals(
                right,
                callee_param_count,
                caller_param_count,
            )),
        },
        NativeExpr::Let { bindings, body } => NativeExpr::Let {
            bindings: bindings
                .iter()
                .map(|binding| {
                    rebase_callee_locals(binding, callee_param_count, caller_param_count)
                })
                .collect(),
            body: Box::new(rebase_callee_locals(
                body,
                callee_param_count,
                caller_param_count,
            )),
        },
        NativeExpr::If { clauses } => NativeExpr::If {
            clauses: clauses
                .iter()
                .map(|(condition, body)| {
                    (
                        rebase_callee_locals(condition, callee_param_count, caller_param_count),
                        rebase_callee_locals(body, callee_param_count, caller_param_count),
                    )
                })
                .collect(),
        },
        NativeExpr::Try {
            protected,
            success,
            failure,
            cleanup,
        } => NativeExpr::Try {
            protected: Box::new(rebase_callee_locals(
                protected,
                callee_param_count,
                caller_param_count,
            )),
            success: Box::new(rebase_callee_locals(
                success,
                callee_param_count,
                caller_param_count,
            )),
            failure: Box::new(rebase_callee_locals(
                failure,
                callee_param_count,
                caller_param_count,
            )),
            cleanup: cleanup
                .iter()
                .map(|value| rebase_callee_locals(value, callee_param_count, caller_param_count))
                .collect(),
        },
        NativeExpr::Suspend {
            operation,
            arguments,
            continuation_id,
            values,
        } => NativeExpr::Suspend {
            operation: *operation,
            arguments: arguments
                .iter()
                .map(|value| rebase_callee_locals(value, callee_param_count, caller_param_count))
                .collect(),
            continuation_id: *continuation_id,
            values: values
                .iter()
                .map(|value| rebase_callee_locals(value, callee_param_count, caller_param_count))
                .collect(),
        },
        _ => body.clone(),
    }
}

/// Direct control edges, kept separate until tail callees have supplied
/// their outward entries and completion roles have been checked.
#[derive(Clone, Default)]
pub(super) struct ProfileEdges {
    pub(super) outward: Vec<u64>,
    pub(super) completions: Vec<u64>,
    pub(super) tails: Vec<usize>,
    jumps: Vec<u64>,
}

impl ProfileEdges {
    pub(super) fn collect(body: &NativeExpr) -> Self {
        Self::scan(body, None)
    }

    /// A closure invocation can contribute both a signature dependency and
    /// control edges. Record both on the same visit, including nested calls.
    pub(super) fn scan(
        body: &NativeExpr,
        mut signatures: Option<&mut Vec<DynamicCallSignature>>,
    ) -> Self {
        let mut edges = Self::default();
        walk_native_expr(body, &mut |expr| {
            if let Some(seen) = signatures.as_deref_mut() {
                if let NativeExpr::InvokeClosure {
                    parameter_types,
                    result_type,
                    ..
                }
                | NativeExpr::InvokeClosureThen {
                    parameter_types,
                    result_type,
                    ..
                } = expr
                {
                    if !seen
                        .iter()
                        .any(|s| s.result == *result_type && s.parameters == *parameter_types)
                    {
                        seen.push(DynamicCallSignature {
                            parameters: parameter_types.clone(),
                            result: *result_type,
                        });
                    }
                }
            }
            match expr {
                NativeExpr::Suspend {
                    continuation_id, ..
                } => edges.outward.push(*continuation_id),
                NativeExpr::TailCall { function, .. } => edges.tails.push(*function),
                NativeExpr::ContinuationTailCall {
                    continuation_id, ..
                } => edges.jumps.push(*continuation_id),
                NativeExpr::CallThen {
                    resumes,
                    completion_continuation_id,
                    failure,
                    ..
                } => {
                    edges
                        .outward
                        .extend(resumes.iter().map(|resume| resume.callee_continuation_id));
                    edges.completions.push(*completion_continuation_id);
                    edges.completions.extend(failure.iter().map(|exit| exit.id));
                }
                NativeExpr::InvokeClosureThen {
                    resumes,
                    completion_continuation_id,
                    ..
                } => {
                    edges
                        .outward
                        .extend(resumes.iter().map(|resume| resume.callee_continuation_id));
                    edges.completions.push(*completion_continuation_id);
                }
                _ => {}
            }
        });
        edges
    }

    pub(super) fn resolve_tails(&mut self, tails: &TailEntries) {
        for target in self.tails.drain(..) {
            if let Some(resumes) = tails.entries().get(&target) {
                self.outward.extend(resumes.iter().map(|(id, _)| *id));
            }
        }
    }

    pub(super) fn successors(&self) -> Vec<u64> {
        let mut ids = self.outward.clone();
        ids.extend_from_slice(&self.completions);
        ids.extend_from_slice(&self.jumps);
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

pub(in crate::compiler::native_ir) fn walk_native_expr(
    expr: &NativeExpr,
    visit: &mut impl FnMut(&NativeExpr),
) {
    visit(expr);
    match expr {
        NativeExpr::ManagedOperation { args, .. }
        | NativeExpr::Call { args, .. }
        | NativeExpr::TailCall { args, .. }
        | NativeExpr::ContinuationTailCall { args, .. } => {
            for arg in args {
                walk_native_expr(arg, visit);
            }
        }
        NativeExpr::MakeClosure { captures, .. } => {
            for capture in captures {
                walk_native_expr(capture, visit);
            }
        }
        NativeExpr::Construct { fields, .. } => {
            for field in fields {
                walk_native_expr(field, visit);
            }
        }
        NativeExpr::InvokeClosure { callee, args, .. } => {
            walk_native_expr(callee, visit);
            for arg in args {
                walk_native_expr(arg, visit);
            }
        }
        NativeExpr::InvokeClosureThen {
            callee,
            args,
            values,
            ..
        } => {
            walk_native_expr(callee, visit);
            for value in args.iter().chain(values) {
                walk_native_expr(value, visit);
            }
        }
        NativeExpr::CallThen { args, values, .. }
        | NativeExpr::Suspend {
            arguments: args,
            values,
            ..
        } => {
            for value in args.iter().chain(values) {
                walk_native_expr(value, visit);
            }
        }
        NativeExpr::Neg(value)
        | NativeExpr::FloatNeg(value)
        | NativeExpr::FloatFloor(value)
        | NativeExpr::FloatCeil(value)
        | NativeExpr::Reraise(value)
        | NativeExpr::IntToFloat(value)
        | NativeExpr::Not(value) => walk_native_expr(value, visit),
        NativeExpr::Binary { left, right, .. } => {
            walk_native_expr(left, visit);
            walk_native_expr(right, visit);
        }
        NativeExpr::Let { bindings, body } => {
            for binding in bindings {
                walk_native_expr(binding, visit);
            }
            walk_native_expr(body, visit);
        }
        NativeExpr::If { clauses } => {
            for (condition, body) in clauses {
                walk_native_expr(condition, visit);
                walk_native_expr(body, visit);
            }
        }
        NativeExpr::Try {
            protected,
            success,
            failure,
            cleanup,
        } => {
            walk_native_expr(protected, visit);
            walk_native_expr(success, visit);
            walk_native_expr(failure, visit);
            for value in cleanup {
                walk_native_expr(value, visit);
            }
        }
        NativeExpr::Unit
        | NativeExpr::Int(_)
        | NativeExpr::Float(_)
        | NativeExpr::Bool(_)
        | NativeExpr::AtomLiteral(_)
        | NativeExpr::ManagedLiteral { .. }
        | NativeExpr::Param(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_callback_requires_all_targets_to_be_synchronous() {
        let signature = DynamicCallSignature {
            parameters: vec![NativeType::Bool],
            result: NativeType::Float,
        };
        let call = NativeExpr::InvokeClosure {
            callee: Box::new(NativeExpr::Param(0)),
            args: vec![NativeExpr::Bool(false)],
            parameter_types: signature.parameters.clone(),
            result_type: signature.result,
        };
        let body = NativeExpr::Try {
            protected: Box::new(NativeExpr::Float(1.0_f64.to_bits())),
            success: Box::new(NativeExpr::Param(1)),
            failure: Box::new(call),
            cleanup: vec![NativeExpr::Unit],
        };
        let proven = |dynamic: &DynamicCallProfiles| {
            is_non_suspending_with_profiles(&body, &HashSet::new(), &HashMap::new(), dynamic)
        };
        let mut dynamic = DynamicCallProfiles::new();
        assert!(!proven(&dynamic));
        dynamic.insert(signature.clone(), Vec::new());
        assert!(!proven(&dynamic));
        for id in [1, 2] {
            dynamic
                .get_mut(&signature)
                .unwrap()
                .push(DynamicTargetProfile {
                    export_id: id,
                    source: format!("app.Callbacks.target{id}"),
                    profile: ComposedCallProfile::pure(),
                });
        }
        assert!(proven(&dynamic));
        let target = &mut dynamic.get_mut(&signature).unwrap()[1];
        std::sync::Arc::make_mut(&mut target.profile.entries).push(7);
        assert!(!proven(&dynamic));
    }
}

#[cfg(test)]
mod family_tests {
    use super::*;

    fn record(id: u64, body: NativeExpr) -> NativeContinuation {
        NativeContinuation {
            id,
            source_module: "app.Siblings".into(),
            source_function: "choose".into(),
            source_arity: 0,
            source_span: None,
            capture_names: vec![],
            params: vec![NativeType::Bool],
            return_type: NativeType::Bool,
            body,
        }
    }

    fn jump(continuation_id: u64) -> NativeExpr {
        NativeExpr::ContinuationTailCall {
            continuation_id,
            args: vec![],
        }
    }

    fn invoke(result_type: NativeType) -> NativeExpr {
        NativeExpr::InvokeClosure {
            callee: Box::new(NativeExpr::Param(0)),
            args: vec![NativeExpr::Bool(false)],
            parameter_types: vec![NativeType::Bool],
            result_type,
        }
    }

    #[test]
    fn shared_edges_reject_missing_roots_and_preserve_signature_order() {
        let records = [record(1, invoke(NativeType::Float)), record(2, jump(1))];
        let profiles = HashMap::new();
        let dynamic = HashMap::new();
        let mut analysis =
            ContinuationAnalysis::single(&records, &profiles, &dynamic).track_dependencies(true);
        let first = NativeExpr::Let {
            bindings: vec![invoke(NativeType::Bool)],
            body: Box::new(jump(2)),
        };
        let profile = analysis.build(&first).unwrap();
        assert_eq!(
            profile
                .continuations
                .iter()
                .map(|c| c.id)
                .collect::<Vec<_>>(),
            [2, 1]
        );
        let missing = NativeExpr::Let {
            bindings: vec![invoke(NativeType::Bool), invoke(NativeType::Int)],
            body: Box::new(jump(99)),
        };
        let error = analysis.build(&missing).err().unwrap().to_string();
        assert!(error.contains("absent continuation 99"), "{error}");
        let reversed = analysis.build(&jump(1)).unwrap();
        assert_eq!(
            reversed
                .continuations
                .iter()
                .map(|c| c.id)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(analysis.build(&first).unwrap() == profile);
        assert!(analysis.available.get().is_none());
        assert_eq!(
            analysis
                .into_signatures()
                .iter()
                .map(|s| s.result)
                .collect::<Vec<_>>(),
            [NativeType::Bool, NativeType::Float, NativeType::Int]
        );
    }

    #[test]
    fn shared_edges_keep_tail_resolution_and_external_entries_local_to_each_root() {
        use crate::compiler::native_ir::NativeTransitionOperation;
        let suspend = |continuation_id| NativeExpr::Suspend {
            operation: NativeTransitionOperation::Yield,
            arguments: vec![],
            continuation_id,
            values: vec![],
        };
        let leaf = |id| {
            ComposedCallProfile::new(
                &suspend(id),
                &[record(id, NativeExpr::Unit)],
                &HashMap::new(),
            )
            .unwrap()
        };
        let tail = |function| NativeExpr::TailCall {
            function,
            args: vec![],
            yield_continuation_id: None,
        };
        let records = [record(1, tail(7))];
        let profiles = HashMap::from([(7, leaf(70)), (8, leaf(80))]);
        let dynamic = HashMap::from([(
            DynamicCallSignature {
                parameters: vec![],
                result: NativeType::Bool,
            },
            vec![DynamicTargetProfile {
                export_id: 9,
                source: "other".into(),
                profile: leaf(90),
            }],
        )]);
        let mut analysis =
            ContinuationAnalysis::single(&records, &profiles, &dynamic).track_dependencies(true);
        for root in [jump(1), tail(8), suspend(90), suspend(80), jump(1)] {
            let expected = ContinuationAnalysis::single(&records, &profiles, &dynamic)
                .build(&root)
                .unwrap();
            assert!(analysis.build(&root).unwrap() == expected);
        }
        assert_eq!(
            analysis.shared_edges.as_ref().unwrap().get().unwrap()[0].tails,
            [7]
        );
        assert_eq!(analysis.available.get().unwrap().len(), 3);
        assert!(analysis.build(&suspend(100)).is_err());
        assert_eq!(analysis.build(&jump(1)).unwrap().entries.as_slice(), &[70]);
    }
}
