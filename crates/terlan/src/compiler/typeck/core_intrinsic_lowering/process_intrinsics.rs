//! Typed VM process and message intrinsic lowering.

use super::*;

pub(super) fn core_typed_process_intrinsic_expr_from_parts(
    module: &str,
    function: &str,
    type_args: &[crate::terlan_syntax::SyntaxTypeOutput],
    args: Vec<CoreExpr>,
    span: Span,
) -> Option<CoreExpr> {
    if module != "std.vm.Process" {
        return None;
    }
    if type_args.is_empty() {
        return core_process_lifecycle_value(function, args);
    }
    if type_args.len() != 1 {
        return None;
    }
    let value_type = core_type_from_text(&type_args[0].text)?;
    core_typed_process_intrinsic_expr_from_core_parts(module, function, value_type, args, span)
}

/// Builds one typed VM process intrinsic after generic receiver resolution.
///
/// Syntax lowering handles explicit type arguments before CoreIR exists.
/// Receiver dispatch can determine the same argument only during application
/// specialization, so both paths must share this exact intrinsic mapping.
pub(crate) fn core_typed_process_intrinsic_expr_from_core_parts(
    module: &str,
    function: &str,
    value_type: CoreType,
    args: Vec<CoreExpr>,
    span: Span,
) -> Option<CoreExpr> {
    if module != "std.vm.Process" {
        return None;
    }
    let mut args = args;
    let (id, return_type) = match (function, args.len()) {
        ("entry", 1) => (
            CoreIntrinsicId::VmProcessEntry(value_type.clone()),
            CoreType::Apply {
                constructor: "std.vm.Process.Entry".to_string(),
                args: vec![value_type],
            },
        ),
        ("current", 0) => (
            CoreIntrinsicId::VmProcessCurrent(value_type.clone()),
            CoreType::Apply {
                constructor: "std.vm.Process.Process".to_string(),
                args: vec![value_type],
            },
        ),
        ("resource_kind", 1) => return args.into_iter().next(),
        ("send", 2) => (
            CoreIntrinsicId::VmProcessSendMessage(value_type),
            CoreType::Named("Unit".to_string()),
        ),
        ("next_message_id" | "inspect_message" | "accept_message", 2) => {
            let result = if function == "next_message_id" {
                CoreType::Int
            } else {
                CoreType::Apply {
                    constructor: "std.vm.Message.Message".into(),
                    args: vec![value_type.clone()],
                }
            };
            args.insert(0, CoreExpr::Atom(function.into()));
            (CoreIntrinsicId::VmProcessReceiveMessage(value_type), result)
        }
        ("receive", 0) => (
            CoreIntrinsicId::VmProcessReceiveMessage(value_type.clone()),
            CoreType::Apply {
                constructor: "std.vm.Message.Message".to_string(),
                args: vec![value_type],
            },
        ),
        ("spawn", 1) => (
            CoreIntrinsicId::VmProcessSpawn(value_type.clone()),
            CoreType::Apply {
                constructor: "std.vm.Process.Process".to_string(),
                args: vec![value_type],
            },
        ),
        ("spawn_detached", 1) => (
            CoreIntrinsicId::VmProcessSpawnDetached(value_type.clone()),
            CoreType::Apply {
                constructor: "std.vm.Process.Process".to_string(),
                args: vec![value_type],
            },
        ),
        ("link", 1) => (
            CoreIntrinsicId::VmProcessLink(value_type),
            CoreType::Named("Unit".to_string()),
        ),
        ("unlink", 1) => (CoreIntrinsicId::VmProcessUnlink(value_type), CoreType::Bool),
        ("monitor", 1) => (
            CoreIntrinsicId::VmProcessMonitor(value_type.clone()),
            CoreType::Apply {
                constructor: "std.vm.Process.Monitor".to_string(),
                args: vec![value_type],
            },
        ),
        ("demonitor", 1) => (
            CoreIntrinsicId::VmProcessDemonitor(value_type),
            CoreType::Bool,
        ),
        ("acquire", 1) => (
            CoreIntrinsicId::VmProcessAcquireResource(value_type.clone()),
            CoreType::Apply {
                constructor: "std.vm.Process.Resource".to_string(),
                args: vec![value_type],
            },
        ),
        ("release", 1) => (
            CoreIntrinsicId::VmProcessReleaseResource(value_type),
            CoreType::Bool,
        ),
        ("cancel", 1) => (
            CoreIntrinsicId::VmProcessCancel(value_type),
            CoreType::Named("Unit".to_string()),
        ),
        _ => return None,
    };
    Some(CoreExpr::Intrinsic(CoreIntrinsicCall {
        id,
        args,
        return_type,
        effects: core_vm_effect_execution_set(),
        span,
    }))
}

fn core_process_lifecycle_value(function: &str, args: Vec<CoreExpr>) -> Option<CoreExpr> {
    match (function, args.len()) {
        // Preserve the checked timer identity until receiver dispatch finishes.
        ("timer", 1) => Some(CoreExpr::Cast {
            expr: Box::new(args.into_iter().next()?),
            target_type: CoreType::Named("std.vm.Process.Timer".into()),
        }),
        // Receiver dispatch still needs this nominal identity. The native cast
        // erases to the same integer after `.fail()` has selected its owner.
        ("exit_reason", 1) => Some(CoreExpr::Cast {
            expr: Box::new(args.into_iter().next()?),
            target_type: CoreType::Named("std.vm.Process.ExitReason".into()),
        }),
        ("priority", 0) => Some(CoreExpr::Int(1)),
        ("normal", 0) => Some(CoreExpr::Int(2)),
        ("background", 0) => Some(CoreExpr::Int(3)),
        _ => None,
    }
}

pub(super) fn core_typed_message_expr_from_parts(
    module: &str,
    function: &str,
    type_args: &[crate::terlan_syntax::SyntaxTypeOutput],
    args: Vec<CoreExpr>,
) -> Option<CoreExpr> {
    if module != "std.vm.Message" || type_args.len() != 1 || args.len() != 1 {
        return None;
    }
    core_type_from_text(&type_args[0].text)?;
    matches!(function, "wrap" | "unwrap")
        .then(|| args.into_iter().next())
        .flatten()
}
