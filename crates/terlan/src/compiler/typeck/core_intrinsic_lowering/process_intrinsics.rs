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
        ("resource_kind", 1) => {
            return Some(process_descriptor(
                args.pop()?,
                CoreType::Apply {
                    constructor: "std.vm.Process.ResourceKind".into(),
                    args: vec![value_type],
                },
            ));
        }
        ("send", 2) => (
            CoreIntrinsicId::VmProcessSendMessage(value_type),
            CoreType::unit(),
        ),
        ("request_id", 1) => return Some(process_descriptor(args.pop()?, CoreType::Int)),
        ("next_message_id" | "next_monitored_id" | "inspect_message" | "accept_message", 2) => {
            let result = if matches!(function, "next_message_id" | "next_monitored_id") {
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
        ("link", 1) => (CoreIntrinsicId::VmProcessLink(value_type), CoreType::unit()),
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
            CoreType::unit(),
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

// Descriptors have an integer ABI, but receiver dispatch still needs
// the checked nominal identity (including any phantom resource family).
fn process_descriptor(expr: CoreExpr, target_type: CoreType) -> CoreExpr {
    CoreExpr::Cast {
        expr: Box::new(expr),
        target_type,
    }
}

fn core_process_lifecycle_value(function: &str, mut args: Vec<CoreExpr>) -> Option<CoreExpr> {
    let (value, name) = match (function, args.len()) {
        ("timer", 1) => (args.pop()?, "Timer"),
        ("exit_reason", 1) => (args.pop()?, "ExitReason"),
        ("priority", 0) => (CoreExpr::Int(1), "SchedulingClass"),
        ("normal", 0) => (CoreExpr::Int(2), "SchedulingClass"),
        ("background", 0) => (CoreExpr::Int(3), "SchedulingClass"),
        _ => return None,
    };
    Some(process_descriptor(
        value,
        CoreType::Named(format!("std.vm.Process.{name}")),
    ))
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
    core_typed_message_expr(function, core_type_from_text(&type_args[0].text)?, args)
}

/// Most envelopes erase without changing storage. An open or numeric
/// payload, however, may require a checked box. Preserve its declared
/// domain so receiver inference cannot replace it with a producer type.
pub(crate) fn core_typed_message_expr(
    function: &str,
    payload: CoreType,
    mut args: Vec<CoreExpr>,
) -> Option<CoreExpr> {
    if args.len() != 1 {
        return None;
    }
    let value = args.pop()?;
    match function {
        "wrap"
            if matches!(
                payload,
                CoreType::Term | CoreType::Dynamic | CoreType::Number
            ) =>
        {
            Some(CoreExpr::Cast {
                expr: Box::new(value),
                target_type: CoreType::Apply {
                    constructor: "std.vm.Message.Message".into(),
                    args: vec![payload],
                },
            })
        }
        "wrap" | "unwrap" => Some(value),
        _ => None,
    }
}
