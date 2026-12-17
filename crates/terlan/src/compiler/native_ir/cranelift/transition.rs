use cranelift_codegen::ir::{condcodes::IntCC, InstBuilder, Value};
use cranelift_frontend::FunctionBuilder;

use super::super::{status, NativeTransitionOperation};

const TRANSITION_ARGUMENT_COUNTS: (usize, usize, usize) = (2, 5, 3);

pub(super) struct TransitionFlags {
    pub(super) sent: Value,
    pub(super) typed_sent: Value,
    pub(super) typed_received: Value,
    selected: Value,
    pub(super) injected_input: Value,
    pub(super) one_argument: Value,
    pub(super) transitioned: Value,
    pub(super) capability: Value,
}

pub(super) fn transition_status(operation: NativeTransitionOperation) -> i32 {
    match operation {
        NativeTransitionOperation::Debug => status::DEBUG,
        NativeTransitionOperation::Identity => status::IDENTITY,
        NativeTransitionOperation::Yield => status::YIELD,
        NativeTransitionOperation::Send => status::SEND,
        NativeTransitionOperation::SendTyped => status::SEND_TYPED,
        NativeTransitionOperation::Receive => status::RECEIVE,
        NativeTransitionOperation::ReceiveTyped => status::RECEIVE_TYPED,
        NativeTransitionOperation::ReceiveSelected => status::RECEIVE_SELECTED,
        NativeTransitionOperation::Spawn => status::SPAWN,
        NativeTransitionOperation::SpawnDetached => status::SPAWN_DETACHED,
        NativeTransitionOperation::Timer => status::TIMER,
        NativeTransitionOperation::Link => status::LINK,
        NativeTransitionOperation::Unlink => status::UNLINK,
        NativeTransitionOperation::Monitor => status::MONITOR,
        NativeTransitionOperation::Demonitor => status::DEMONITOR,
        NativeTransitionOperation::Resource => status::RESOURCE,
        NativeTransitionOperation::ResourceRelease => status::RESOURCE_RELEASE,
        NativeTransitionOperation::Cancellation => status::CANCELLATION,
        NativeTransitionOperation::Failure => status::FAILURE,
        NativeTransitionOperation::FailureTyped => status::FAILURE_TYPED,
        NativeTransitionOperation::Scheduling => status::SCHEDULING,
        NativeTransitionOperation::Capability => status::CAPABILITY,
        NativeTransitionOperation::Supervision => status::SUPERVISION,
    }
}

pub(super) fn transition_flags(
    builder: &mut FunctionBuilder<'_>,
    call_status: Value,
) -> TransitionFlags {
    let debugged = status_flag(builder, call_status, status::DEBUG);
    let identified = status_flag(builder, call_status, status::IDENTITY);
    let yielded = status_flag(builder, call_status, status::YIELD);
    let sent = status_flag(builder, call_status, status::SEND);
    let typed_sent = status_flag(builder, call_status, status::SEND_TYPED);
    let received = status_flag(builder, call_status, status::RECEIVE);
    let typed_received = status_flag(builder, call_status, status::RECEIVE_TYPED);
    let spawned = status_flag(builder, call_status, status::SPAWN);
    let detached = status_flag(builder, call_status, status::SPAWN_DETACHED);
    let spawned = builder.ins().bor(spawned, detached);
    let timed = status_flag(builder, call_status, status::TIMER);
    let linked = status_flag(builder, call_status, status::LINK);
    let unlinked = status_flag(builder, call_status, status::UNLINK);
    let monitored = status_flag(builder, call_status, status::MONITOR);
    let demonitored = status_flag(builder, call_status, status::DEMONITOR);
    let resource = status_flag(builder, call_status, status::RESOURCE);
    let resource_released = status_flag(builder, call_status, status::RESOURCE_RELEASE);
    let cancelled = status_flag(builder, call_status, status::CANCELLATION);
    let failed = status_flag(builder, call_status, status::FAILURE);
    let failed_typed = status_flag(builder, call_status, status::FAILURE_TYPED);
    let failed = builder.ins().bor(failed, failed_typed);
    let scheduled = status_flag(builder, call_status, status::SCHEDULING);
    let capability = status_flag(builder, call_status, status::CAPABILITY);
    let supervision = status_flag(builder, call_status, status::SUPERVISION);
    let capability = builder.ins().bor(capability, supervision);
    let any_sent = builder.ins().bor(sent, typed_sent);
    let yielded_or_sent = builder.ins().bor(yielded, any_sent);
    let debugged_or_effect = builder.ins().bor(debugged, yielded_or_sent);
    let timed_or_linked = builder.ins().bor(timed, linked);
    let effect_transition = builder.ins().bor(debugged_or_effect, timed_or_linked);
    let selected = status_flag(builder, call_status, status::RECEIVE_SELECTED);
    let any_received = builder.ins().bor(received, typed_received);
    let any_received = builder.ins().bor(any_received, selected);
    let received_or_spawned = builder.ins().bor(any_received, spawned);
    let received_spawned_or_identified = builder.ins().bor(received_or_spawned, identified);
    let relationship_removed = builder.ins().bor(unlinked, demonitored);
    let removed = builder.ins().bor(relationship_removed, resource_released);
    let monitored_or_resource = builder.ins().bor(monitored, resource);
    let monitored_or_resource = builder.ins().bor(monitored_or_resource, removed);
    let injected_input = builder
        .ins()
        .bor(received_spawned_or_identified, monitored_or_resource);
    let terminal = builder.ins().bor(cancelled, failed);
    let terminal_or_scheduled = builder.ins().bor(terminal, scheduled);
    let effect_or_terminal = builder.ins().bor(effect_transition, terminal_or_scheduled);
    let transitioned = builder.ins().bor(effect_or_terminal, injected_input);
    let transitioned = builder.ins().bor(transitioned, capability);
    let spawned_or_timed = builder.ins().bor(spawned, timed);
    let linked_or_monitored = builder.ins().bor(linked, monitored);
    let linked_or_monitored = builder.ins().bor(linked_or_monitored, removed);
    let resource_or_terminal = builder.ins().bor(resource, terminal_or_scheduled);
    let relationship_or_resource = builder.ins().bor(linked_or_monitored, resource_or_terminal);
    let one_argument = builder
        .ins()
        .bor(spawned_or_timed, relationship_or_resource);
    TransitionFlags {
        sent,
        typed_sent,
        typed_received,
        selected,
        injected_input,
        one_argument,
        transitioned,
        capability,
    }
}

/// Derives the VM frame width for one transitioned call before caller captures.
pub(super) fn expected_value_count(
    builder: &mut FunctionBuilder<'_>,
    flags: &TransitionFlags,
    actual_count: Value,
    callee_capture_count: usize,
) -> Value {
    let send_count = builder
        .ins()
        .uextend(cranelift_codegen::ir::types::I64, flags.sent);
    let send_count = builder
        .ins()
        .imul_imm_s(send_count, TRANSITION_ARGUMENT_COUNTS.0 as i64);
    let typed_send_count = builder
        .ins()
        .uextend(cranelift_codegen::ir::types::I64, flags.typed_sent);
    let typed_send_count = builder
        .ins()
        .imul_imm_s(typed_send_count, TRANSITION_ARGUMENT_COUNTS.1 as i64);
    let send_count = builder.ins().iadd(send_count, typed_send_count);
    let one_count = builder
        .ins()
        .uextend(cranelift_codegen::ir::types::I64, flags.one_argument);
    let typed_receive_count = builder
        .ins()
        .uextend(cranelift_codegen::ir::types::I64, flags.typed_received);
    let typed_receive_count = builder
        .ins()
        .imul_imm_s(typed_receive_count, TRANSITION_ARGUMENT_COUNTS.2 as i64);
    let selected = builder
        .ins()
        .uextend(cranelift_codegen::ir::types::I64, flags.selected);
    let selected = builder.ins().imul_imm_s(selected, 6);
    let transition_count = builder.ins().iadd(send_count, one_count);
    let transition_count = builder.ins().iadd(transition_count, selected);
    let transition_count = builder.ins().iadd(transition_count, typed_receive_count);
    let expected = builder
        .ins()
        .iadd_imm_s(transition_count, callee_capture_count as i64);
    let injected_count = builder
        .ins()
        .uextend(cranelift_codegen::ir::types::I64, flags.injected_input);
    let expected = builder.ins().isub(expected, injected_count);
    builder
        .ins()
        .select(flags.capability, actual_count, expected)
}

fn status_flag(builder: &mut FunctionBuilder<'_>, call_status: Value, status: i32) -> Value {
    builder
        .ins()
        .icmp_imm_s(IntCC::Equal, call_status, i64::from(status))
}
