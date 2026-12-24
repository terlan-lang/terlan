//! Inline single-use synchronous completions within their owning object.
//! Keep the validated graph intact for suspension, identity and cache analysis.

use super::super::{
    call_composition::walk_native_expr, is_materialized_continuation_module, NativeExpr,
    NativeFunction, NativeModule,
};
use std::collections::HashSet;

/// Indexed by destination. The source must have exactly one straight-line
/// path to this body. Forward edges bound the chain by the shard size.
pub(super) fn embedded_completions<'a>(
    functions: &[(&NativeModule, &'a NativeFunction)],
    suspending: &[bool],
    components: &[Vec<usize>],
    outward: &HashSet<u64>,
) -> Vec<Option<&'a NativeExpr>> {
    let mut embedded = vec![None; functions.len()];
    if !functions
        .iter()
        .any(|(module, _)| is_materialized_continuation_module(module))
    {
        return embedded;
    }
    let mut uses = vec![0usize; functions.len()];
    let mut record = |index: usize| {
        if let Some(count) = uses.get_mut(index) {
            *count += 1;
        }
    };
    for &(_, function) in functions {
        walk_native_expr(&function.body, &mut |expr| match expr {
            NativeExpr::Call { function, .. } | NativeExpr::TailCall { function, .. } => {
                record(*function)
            }
            NativeExpr::CallThen {
                function,
                completion_function,
                failure,
                ..
            } => {
                record(*function);
                if let Some(target) = completion_function {
                    record(*target);
                }
                if let Some(handler) = failure.and_then(|exit| exit.function) {
                    record(handler);
                }
            }
            NativeExpr::InvokeClosureThen {
                completion_function: Some(target),
                ..
            } => record(*target),
            _ => {}
        });
    }
    let recursive = components.iter().flatten().copied().collect::<HashSet<_>>();
    for (index, &(module, source)) in functions.iter().enumerate() {
        if suspending[index]
            || recursive.contains(&index)
            || !is_materialized_continuation_module(module)
        {
            continue;
        }
        let mut tail = &source.body;
        while let NativeExpr::Let { body, .. } = tail {
            tail = body;
        }
        let NativeExpr::CallThen {
            function,
            failure: None,
            resumes,
            completion_function: Some(next),
            completion_continuation_id,
            values,
            ..
        } = tail
        else {
            continue;
        };
        let Some(&(owner, target)) = functions.get(*next) else {
            continue;
        };
        if *next > index
            && std::ptr::eq(module, owner)
            && !target.public
            && uses[*next] == 1
            && !recursive.contains(next)
            && !outward.contains(completion_continuation_id)
            && !suspending[*next]
            && suspending.get(*function) == Some(&false)
            && resumes.is_empty()
            && values.len() + 1 == target.params.len()
            && values
                .iter()
                .all(|value| matches!(value, NativeExpr::Param(_)))
            && target.params.last() == Some(&functions[*function].1.return_type)
            && source.return_type == target.return_type
        {
            embedded[*next] = Some(&target.body);
        }
    }
    embedded
}
