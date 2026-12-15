#![forbid(unsafe_code)]

//! Source service metadata contracts. The VM supplies the calling actor's
//! snapshot; this package has no thread-local state or access to other actors.

use terlan_runtime_abi::{native_record, NativeContextBinding, NativeValue};
use terlan_service_foundation::RequestContext;

mod context_input;
pub use context_input::context_from_descriptor;

#[derive(Clone, Debug, Default)]
pub struct ActorContext {
    pub metadata: Option<RequestContext>,
    pub cancelled: bool,
}

pub type ActorContextBinding = NativeContextBinding<ActorContext>;

/// Read-only, zero-argument lookup against the exact admitted actor snapshot.
pub static CURRENT: ActorContextBinding =
    ActorContextBinding::new("std.service.context.current", 0, |context, _| {
        Ok(context.metadata.clone().map(context_descriptor).into())
    });

/// The VM samples the calling actor's live host lifecycle at the call boundary.
pub static CANCELLED: ActorContextBinding =
    ActorContextBinding::new("std.service.context.cancelled", 0, |context, _| {
        Ok(NativeValue::Bool(context.cancelled))
    });

/// One shared source representation for HTTP snapshots and actor-local reads.
pub fn context_descriptor(context: RequestContext) -> NativeValue {
    let RequestContext {
        request_id,
        connection_id,
        route_id,
        handler_id,
        release_id,
        actor_id,
        source,
        trace,
        deadline_ns,
        ..
    } = context;
    let terlan_service_foundation::SourceIdentity {
        module: module_name,
        function: function_name,
        file,
        line,
    } = source;
    let line = i64::from(line);
    let source = native_record!(Source, { module_name, function_name, file, line });
    let trace = trace.map(|trace| {
        let terlan_service_foundation::TraceContext {
            trace_id,
            parent_span_id,
            sampled,
            ..
        } = trace;
        native_record!(Trace, { trace_id, parent_span_id, sampled })
    });
    let deadline = deadline_ns.map(|monotonic_ns| native_record!(Deadline, { monotonic_ns }));
    native_record!(RequestContext, { request_id, connection_id, route_id, handler_id, release_id, actor_id, source, trace, deadline })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actor_read_is_optional_and_rejects_arguments_without_changing_snapshot() {
        let mut context = ActorContext::default();
        assert_eq!(
            CURRENT.call(&mut context, &[]).unwrap(),
            NativeValue::from(None::<NativeValue>)
        );
        assert!(CURRENT.call(&mut context, &[NativeValue::Int(1)]).is_err());
        assert!(context.metadata.is_none());
        for cancelled in [false, true] {
            context.cancelled = cancelled;
            assert_eq!(
                CANCELLED.call(&mut context, &[]).unwrap(),
                NativeValue::Bool(cancelled)
            );
            assert!(CANCELLED
                .call(&mut context, &[NativeValue::Int(1)])
                .is_err());
            assert_eq!(context.cancelled, cancelled);
        }
    }
}
